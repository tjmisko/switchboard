use crate::{
    Harness, Process, Switchboard,
    events::{Action, Event, EventKind, Hook, Provided},
    harness::{Custom, Source},
    process::{PROVIDER_BOOT, PROVIDER_PID, ProcessKey},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    io,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use tokio::{net::UnixDatagram, sync::mpsc};

pub type Heard = HashMap<ProcessKey, i64>;

pub static RECEIVED: AtomicU64 = AtomicU64::new(0);
pub static REJECTED: AtomicU64 = AtomicU64::new(0);

static LOGGED: AtomicBool = AtomicBool::new(false);

pub const PROVIDER_SILENT_MS: i64 = 30_000;
pub const PROVIDER_SESSIONS: usize = 64;

pub const PROVIDER_MAX: usize = 2048;
pub const PROVIDER_SKEW_MS: i64 = 60_000;

const CWD_MAX: usize = 1024;
const LABEL_MAX: usize = 128;
const SESSION_MAX: usize = 200;
const PREFIXED_MAX: usize = 256;

pub fn parse(bytes: &[u8], now: i64) -> Result<Event, &'static str> {
    if bytes.len() > PROVIDER_MAX {
        return Err("datagram too large");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "not utf-8")?;
    let value: Value = serde_json::from_str(text).map_err(|_| "not json")?;
    let Some(object) = value.as_object() else {
        return Err("not an object");
    };
    if object.get("v").and_then(Value::as_u64) != Some(1) {
        return Err("unsupported version");
    }
    let source = object
        .get("source")
        .and_then(Value::as_str)
        .and_then(Source::parse)
        .ok_or("bad source")?;
    let id = object
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|id| (1..=SESSION_MAX).contains(&id.len()))
        .filter(|id| !id.chars().any(char::is_control))
        .ok_or("bad session_id")?;
    let session = format!("{}:{id}", source.as_str());
    if session.len() > PREFIXED_MAX {
        return Err("bad session_id");
    }
    let action = match object.get("event").and_then(Value::as_str).ok_or("bad event")? {
        "SessionStart" => Some(Action::SessionStart),
        "RunStart" => Some(Action::RunStart),
        "RunEnd" => Some(Action::RunEnd),
        "RunFailed" => Some(Action::RunFailed),
        "AttentionRaise" => Some(Action::AttentionRaise),
        "AttentionClear" => Some(Action::AttentionClear),
        "SessionEnd" => Some(Action::SessionEnd),
        "Heartbeat" => None,
        _ => return Err("bad event"),
    };
    let cwd = match object.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(path)) => Some(path)
            .filter(|path| path.starts_with('/') && path.len() <= CWD_MAX && !path.contains('\0'))
            .map(std::path::PathBuf::from),
        Some(_) => return Err("bad cwd"),
    };
    let label = match object.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::String(label)) => Some(
            label
                .chars()
                .filter(|c| !c.is_control())
                .take(LABEL_MAX)
                .collect::<String>(),
        )
        .filter(|label| !label.is_empty()),
        Some(_) => return Err("bad label"),
    };
    let claim = match (object.get("pid"), object.get("starttime")) {
        (None, None) => None,
        (Some(pid), Some(starttime)) => Some((
            pid.as_i64()
                .and_then(|pid| i32::try_from(pid).ok())
                .ok_or("bad pid")?,
            starttime.as_u64().ok_or("bad starttime")?,
        )),
        _ => return Err("pid and starttime come together"),
    };
    let at = object
        .get("at")
        .and_then(Value::as_i64)
        .filter(|at| at.abs_diff(now) <= PROVIDER_SKEW_MS as u64)
        .unwrap_or(now);
    Ok(Event {
        at,
        kind: EventKind::Provided(Provided {
            source,
            session,
            action,
            label,
            cwd,
            claim,
            process: None,
            received: now,
        }),
    })
}

fn live(board: &Switchboard, key: ProcessKey) -> bool {
    board
        .agents()
        .any(|a| a.ended_at.is_none() && a.process.process_key() == key)
}

fn hook(key: ProcessKey, session: &str, action: Action, label: Option<String>, at: i64) -> Event {
    let correlation = matches!(action, Action::AttentionRaise | Action::AttentionClear)
        .then(|| "attention".to_string());
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key),
            session: session.to_string(),
            writer: String::new(),
            correlation,
            action,
            user_input: false,
            label,
            tool: None,
            hint: false,
        }),
    }
}

fn synthetic(board: &Switchboard, source: Source, cwd: Option<std::path::PathBuf>, at: i64) -> Process {
    let mut starttime = at.max(0) as u64;
    while board.contains(ProcessKey {
        pid: PROVIDER_PID,
        starttime,
        boot: PROVIDER_BOOT,
    }) {
        starttime += 1;
    }
    Process {
        pid: PROVIDER_PID,
        ppid: 0,
        tty: 0,
        harness: Harness::External(source),
        cwd,
        state: procfs::process::ProcState::Sleeping,
        starttime,
        boot: PROVIDER_BOOT,
    }
}

pub fn expand(board: &Switchboard, heard: &mut Heard, provided: Provided, at: i64) -> Vec<Event> {
    let Provided {
        source,
        session,
        action,
        label,
        cwd,
        process,
        received,
        ..
    } = provided;
    if let Some(held) = board.holder(&session) {
        if held.provided() {
            heard.insert(held, received);
        }
        let Some(action) = action else {
            return Vec::new();
        };
        let ends = action == Action::SessionEnd && held.provided();
        let mut out = vec![hook(held, &session, action, label, at)];
        if ends {
            heard.remove(&held);
            out.push(Event {
                at,
                kind: EventKind::ProcessDeath(held),
            });
        }
        return out;
    }
    if !matches!(
        action,
        None | Some(Action::SessionStart | Action::RunStart | Action::AttentionRaise)
    ) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let existing = process
        .as_ref()
        .map(Process::process_key)
        .filter(|key| live(board, *key));
    let key = match existing {
        Some(key) => key,
        None => {
            let rows = board
                .agents()
                .filter(|a| {
                    a.ended_at.is_none()
                        && a.process.tty == 0
                        && matches!(a.process.harness, Harness::External(_))
                })
                .count();
            if rows >= PROVIDER_SESSIONS {
                reject("too many provider sessions");
                return Vec::new();
            }
            let process = process
                .filter(|p| !board.contains(p.process_key()))
                .unwrap_or_else(|| synthetic(board, source, cwd, at));
            let key = process.process_key();
            out.push(Event {
                at,
                kind: EventKind::ProcessDetect(process),
            });
            key
        }
    };
    if key.provided() {
        heard.insert(key, received);
    }
    out.push(Event {
        at,
        kind: EventKind::SessionStart {
            key,
            session: session.clone(),
        },
    });
    let action = action.unwrap_or(Action::RunEnd);
    out.push(hook(key, &session, action, label, at));
    out
}

pub fn stale(board: &Switchboard, heard: &mut Heard, now: i64) -> Vec<Event> {
    let keys: Vec<ProcessKey> = board
        .agents()
        .filter(|a| a.ended_at.is_none() && a.process.process_key().provided())
        .map(|a| a.process.process_key())
        .collect();
    heard.retain(|key, _| keys.contains(key));
    let mut out = Vec::new();
    for key in keys {
        let last = *heard.entry(key).or_insert(now);
        if now - last <= PROVIDER_SILENT_MS {
            continue;
        }
        heard.remove(&key);
        out.push(Event {
            at: last,
            kind: EventKind::ProcessDeath(key),
        });
    }
    out
}

fn reject(reason: &str) {
    REJECTED.fetch_add(1, Ordering::Relaxed);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!("switchboard: provider datagram rejected: {reason} (later ones are only counted)");
    }
}

pub async fn listen(
    socket: UnixDatagram,
    tx: mpsc::Sender<Event>,
    customs: &'static [Custom],
) -> io::Result<()> {
    let mut bytes = vec![0; PROVIDER_MAX + 1];
    loop {
        let n = socket.recv(&mut bytes).await?;
        RECEIVED.fetch_add(1, Ordering::Relaxed);
        let mut event = match parse(&bytes[..n], chrono::Utc::now().timestamp_millis()) {
            Ok(event) => event,
            Err(reason) => {
                reject(reason);
                continue;
            }
        };
        if let EventKind::Provided(provided) = &mut event.kind
            && let Some((pid, starttime)) = provided.claim.take()
        {
            let (source, cwd) = (provided.source, provided.cwd.clone());
            provided.process =
                tokio::task::spawn_blocking(move || {
                    crate::process::bind(source, pid, starttime, cwd, customs)
                })
                    .await
                    .ok()
                    .flatten();
        }
        if tx.try_send(event).is_err() {
            reject("event queue full");
        }
    }
}
