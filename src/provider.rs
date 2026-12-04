//! Datagram protocol for sessions reported by other harnesses and tools over
//! Switchboard's providers socket (`providers.sock`).

use crate::{
    Harness, Switchboard,
    harness::{Custom, Source},
    model::agents::AgentKey,
    model::events::{Action, Event, EventKind, Hook, Provided},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    io,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use tokio::{net::UnixDatagram, sync::mpsc};

pub type Heard = HashMap<AgentKey, i64>;

pub static RECEIVED: AtomicU64 = AtomicU64::new(0);
pub static REJECTED: AtomicU64 = AtomicU64::new(0);

static LOGGED: AtomicBool = AtomicBool::new(false);

pub const PROVIDER_SILENT_MS: i64 = 30_000;
pub const PROVIDER_SESSIONS: usize = 64;

pub const PROVIDER_MAX: usize = 2048;
pub const PROVIDER_SKEW_MS: i64 = 60_000;

const CWD_MAX: usize = 1024;
const LABEL_MAX: usize = 128;
const IDENTITY_MAX: usize = 128;
const SESSION_MAX: usize = 200;
const PREFIXED_MAX: usize = 256;

pub enum Datagram {
    Provider(Box<Event>),
    #[cfg(feature = "attention")]
    Reader(crate::reader_wire::Message),
    Ignored,
}

fn decode(bytes: &[u8]) -> Result<serde_json::Map<String, Value>, &'static str> {
    if bytes.len() > PROVIDER_MAX {
        return Err("datagram too large");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "not utf-8")?;
    let value: Value = serde_json::from_str(text).map_err(|_| "not json")?;
    let Value::Object(object) = value else {
        return Err("not an object");
    };
    if object.get("v").and_then(Value::as_u64) != Some(1) {
        return Err("unsupported version");
    }
    Ok(object)
}

pub fn dispatch(bytes: &[u8], now: i64) -> Result<Datagram, &'static str> {
    if bytes.starts_with(crate::reader_wire::MAGIC) {
        if bytes.len() > PROVIDER_MAX {
            return Err("datagram too large");
        }
        #[cfg(feature = "attention")]
        return crate::reader_wire::decode(bytes, now).map(Datagram::Reader);
        #[cfg(not(feature = "attention"))]
        return Ok(Datagram::Ignored);
    }
    let object = decode(bytes)?;
    match object.get("kind") {
        None => provided(&object, now).map(|event| Datagram::Provider(Box::new(event))),
        Some(Value::String(kind)) if kind == "provider" => {
            provided(&object, now).map(|event| Datagram::Provider(Box::new(event)))
        }
        Some(_) => Err("bad kind"),
    }
}

pub fn parse(bytes: &[u8], now: i64) -> Result<Event, &'static str> {
    provided(&decode(bytes)?, now)
}

fn provided(object: &serde_json::Map<String, Value>, now: i64) -> Result<Event, &'static str> {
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
    let action = match object
        .get("event")
        .and_then(Value::as_str)
        .ok_or("bad event")?
    {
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
            provider: identity_field(object, "provider")?,
            model: identity_field(object, "model")?,
            parent: identity_field(object, "parent")?,
            received: now,
        }),
    })
}

fn identity_field(
    object: &serde_json::Map<String, Value>,
    name: &str,
) -> Result<Option<String>, &'static str> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(
            text.chars()
                .filter(|c| !c.is_control())
                .take(IDENTITY_MAX)
                .collect::<String>(),
        )
        .filter(|text| !text.is_empty())),
        Some(_) => Err("bad identity field"),
    }
}

fn live(board: &Switchboard, key: AgentKey) -> bool {
    board
        .agents()
        .any(|a| a.ended_at.is_none() && a.key() == key)
}

fn hook(
    key: AgentKey,
    session: &str,
    action: Action,
    label: Option<String>,
    identity: (Option<String>, Option<String>),
    at: i64,
) -> Event {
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
            model: identity.1,
            provider: identity.0,
            agent_type: None,
        }),
    }
}

fn next_serial(board: &Switchboard, at: i64) -> u64 {
    let mut serial = at.max(0) as u64;
    while board.contains(AgentKey::Reported { serial }) {
        serial += 1;
    }
    serial
}

pub fn expand(board: &Switchboard, heard: &mut Heard, provided: Provided, at: i64) -> Vec<Event> {
    let Provided {
        source,
        session,
        action,
        label,
        cwd,
        process,
        provider,
        model,
        received,
        ..
    } = provided;
    if let Some(held) = board.holder(&session) {
        if held.reported() {
            heard.insert(held, received);
        }
        let Some(action) = action else {
            return Vec::new();
        };
        let ends = action == Action::SessionEnd;
        let mut out = vec![hook(held, &session, action, label, (provider, model), at)];
        if ends && let AgentKey::Reported { serial } = held {
            heard.remove(&held);
            out.push(Event {
                at,
                kind: EventKind::ReportedEnd { serial },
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
        .map(|p| AgentKey::Process(p.process_key()))
        .filter(|key| live(board, *key));
    let key = match existing {
        Some(key) => key,
        None => {
            let rows = board
                .agents()
                .filter(|a| {
                    a.ended_at.is_none()
                        && a.location.is_none()
                        && matches!(a.harness, Harness::External(_))
                })
                .count();
            if rows >= PROVIDER_SESSIONS {
                reject("too many provider sessions");
                return Vec::new();
            }
            let process = process.filter(|p| !board.contains(AgentKey::Process(p.process_key())));
            match process {
                Some(process) => {
                    let key = AgentKey::Process(process.process_key());
                    out.push(Event {
                        at,
                        kind: EventKind::ProcessDetect(process),
                    });
                    key
                }
                None => {
                    let serial = next_serial(board, at);
                    out.push(Event {
                        at,
                        kind: EventKind::ReportedDetect {
                            source,
                            serial,
                            cwd,
                        },
                    });
                    AgentKey::Reported { serial }
                }
            }
        }
    };
    if key.reported() {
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
    out.push(hook(key, &session, action, label, (provider, model), at));
    out
}

pub fn stale(board: &Switchboard, heard: &mut Heard, now: i64) -> Vec<Event> {
    let keys: Vec<AgentKey> = board
        .agents()
        .filter(|a| a.ended_at.is_none() && a.key().reported())
        .map(|a| a.key())
        .collect();
    heard.retain(|key, _| keys.contains(key));
    let mut out = Vec::new();
    for key in keys {
        let last = *heard.entry(key).or_insert(now);
        if now - last <= PROVIDER_SILENT_MS {
            continue;
        }
        heard.remove(&key);
        let AgentKey::Reported { serial } = key else {
            continue;
        };
        out.push(Event {
            at: last,
            kind: EventKind::ReportedEnd { serial },
        });
    }
    out
}

fn reject(reason: &str) {
    REJECTED.fetch_add(1, Ordering::Relaxed);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "switchboard: provider datagram rejected: {reason} (later ones are only counted)"
        );
    }
}

#[cfg(all(feature = "attention", target_os = "linux"))]
async fn receive(socket: &UnixDatagram, bytes: &mut [u8]) -> io::Result<(usize, Option<i32>)> {
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    use std::{io::IoSliceMut, mem::MaybeUninit};
    use tokio::io::Interest;
    loop {
        socket.readable().await?;
        let got = socket.try_io(Interest::READABLE, || {
            let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmCredentials(1))];
            let mut ancillary = RecvAncillaryBuffer::new(&mut space);
            let mut iov = [IoSliceMut::new(&mut *bytes)];
            let received = recvmsg(socket, &mut iov, &mut ancillary, RecvFlags::empty())
                .map_err(io::Error::from)?;
            let pid = ancillary.drain().find_map(|message| match message {
                RecvAncillaryMessage::ScmCredentials(credentials) => {
                    Some(credentials.pid.as_raw_nonzero().get())
                }
                _ => None,
            });
            Ok((received.bytes, pid))
        });
        match got {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
            got => return got,
        }
    }
}

#[cfg(not(all(feature = "attention", target_os = "linux")))]
async fn receive(socket: &UnixDatagram, bytes: &mut [u8]) -> io::Result<(usize, Option<i32>)> {
    Ok((socket.recv(bytes).await?, None))
}

pub async fn listen(
    socket: UnixDatagram,
    tx: mpsc::Sender<Event>,
    customs: &'static [Custom],
    #[cfg(feature = "attention")] readers: mpsc::Sender<crate::readers::Report>,
) -> io::Result<()> {
    #[cfg(all(feature = "attention", target_os = "linux"))]
    if let Err(error) = rustix::net::sockopt::set_socket_passcred(&socket, true) {
        eprintln!("switchboard: reader credentials unavailable: {error}");
    }
    let mut bytes = vec![0; PROVIDER_MAX + 1];
    loop {
        let (n, sender) = receive(&socket, &mut bytes).await?;
        RECEIVED.fetch_add(1, Ordering::Relaxed);
        let now = chrono::Utc::now().timestamp_millis();
        let mut event = match dispatch(&bytes[..n], now) {
            Ok(Datagram::Provider(event)) => *event,
            #[cfg(feature = "attention")]
            Ok(Datagram::Reader(message)) => {
                let Some(pid) = crate::readers::resolve_pid(sender, message.pid) else {
                    reject("reader pid does not match the sender");
                    continue;
                };
                let report = crate::readers::Report {
                    pid,
                    at: message.at,
                    window: message.window,
                    kind: message.kind,
                };
                if readers.try_send(report).is_err() {
                    reject("reader queue full");
                }
                continue;
            }
            Ok(Datagram::Ignored) => continue,
            Err(reason) => {
                reject(reason);
                continue;
            }
        };
        let _ = sender;
        if let EventKind::Provided(provided) = &mut event.kind
            && let Some((pid, starttime)) = provided.claim.take()
        {
            let (source, cwd) = (provided.source, provided.cwd.clone());
            provided.process = tokio::task::spawn_blocking(move || {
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
