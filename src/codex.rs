use crate::{
    events::{Action, Event, EventKind, Hook, Usage},
    harness::Harness,
    limit,
    live::{LiveView, Target},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::PathBuf,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
};

const MAX_LINE: u64 = 1024 * 1024;
const MAX_ID: usize = 200;
const MAX_ROOTS: usize = 16;
const MAX_PENDING: usize = 64;
const MAX_REMEMBERED: usize = 4096;
const HANDSHAKE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    TurnEnd {
        thread: String,
        turn: String,
        at: i64,
    },
    TurnFailed {
        thread: String,
        turn: String,
        at: i64,
        limit: bool,
    },
    Tokens {
        thread: String,
        turn: String,
        at: i64,
        total: u64,
        tokens: [u64; 4],
    },
}

pub fn allowed_request(method: &str) -> bool {
    matches!(method, "initialize" | "thread/turns/list" | "thread/read")
}

pub fn request(id: u64, method: &str, params: Value) -> io::Result<Vec<u8>> {
    if !allowed_request(method) {
        return Err(io::Error::other(format!("{method} is not read-only")));
    }
    let mut line = json!({"id": id, "method": method, "params": params}).to_string();
    line.push('\n');
    Ok(line.into_bytes())
}

pub fn initialized() -> Vec<u8> {
    b"{\"method\":\"initialized\"}\n".to_vec()
}

fn initialize() -> io::Result<Vec<u8>> {
    request(
        1,
        "initialize",
        json!({"clientInfo": {"name": "switchboard", "title": "switchboard observer", "version": "0.1.0"},
            "capabilities": {"experimentalApi": true}}),
    )
}

fn identifier(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    (!text.is_empty() && text.len() <= MAX_ID).then(|| text.to_owned())
}

pub fn turn(thread: &str, turn: &Value, now: i64) -> Option<Observation> {
    let id = identifier(&turn["id"])?;
    let at = turn["completedAt"]
        .as_i64()
        .filter(|secs| *secs > 0)
        .map_or(now, |secs| secs.saturating_mul(1000).min(now));
    let thread = thread.to_owned();
    match turn["status"].as_str()? {
        "completed" | "interrupted" => Some(Observation::TurnEnd {
            thread,
            turn: id,
            at,
        }),
        "failed" => Some(Observation::TurnFailed {
            thread,
            turn: id,
            at,
            limit: limit::codex(&turn["error"]["codexErrorInfo"]),
        }),
        _ => None,
    }
}

fn breakdown(value: &Value) -> Option<[u64; 4]> {
    let count = |name: &str| value[name].as_u64().unwrap_or(0);
    let input = value["inputTokens"].as_u64()?;
    let cached = count("cachedInputTokens");
    let written = count("cacheWriteInputTokens");
    Some([
        input.saturating_sub(cached).saturating_sub(written),
        count("outputTokens"),
        cached,
        written,
    ])
}

pub fn notification(message: &Value, now: i64) -> Vec<Observation> {
    let Some(thread) = identifier(&message["params"]["threadId"]) else {
        return Vec::new();
    };
    match message["method"].as_str() {
        Some("turn/completed") => turn(&thread, &message["params"]["turn"], now)
            .into_iter()
            .collect(),
        Some("thread/tokenUsage/updated") => {
            let usage = &message["params"]["tokenUsage"];
            let (Some(turn), Some(tokens), Some(total)) = (
                identifier(&message["params"]["turnId"]),
                breakdown(&usage["last"]),
                usage["total"]["totalTokens"].as_u64(),
            ) else {
                return Vec::new();
            };
            vec![Observation::Tokens {
                thread,
                turn,
                at: now,
                total,
                tokens,
            }]
        }
        _ => Vec::new(),
    }
}

pub fn turns_result(thread: &str, result: &Value, now: i64) -> Vec<Observation> {
    result["data"]
        .as_array()
        .and_then(|turns| turns.first())
        .and_then(|newest| turn(thread, newest, now))
        .into_iter()
        .collect()
}

#[derive(Default)]
pub struct Observer {
    emitted: HashSet<(String, String, u64)>,
}

impl Observer {
    fn first_time(&mut self, thread: &str, turn: &str, discriminator: u64) -> bool {
        if self.emitted.len() >= MAX_REMEMBERED {
            self.emitted.clear();
        }
        self.emitted
            .insert((thread.to_owned(), turn.to_owned(), discriminator))
    }

    pub fn events(&mut self, observed: Vec<Observation>, roots: &[Target]) -> Vec<Event> {
        let mut out = Vec::new();
        for observation in observed {
            let (thread, turn, at, kind) = match &observation {
                Observation::TurnEnd { thread, turn, at } => (thread, turn, *at, 0),
                Observation::TurnFailed {
                    thread,
                    turn,
                    at,
                    limit,
                } => (thread, turn, *at, 1 + u64::from(*limit)),
                Observation::Tokens {
                    thread,
                    turn,
                    at,
                    total,
                    ..
                } => (thread, turn, *at, total.saturating_add(3)),
            };
            let Some(root) = roots.iter().find(|t| {
                t.harness == Harness::Codex && t.session.as_deref() == Some(thread.as_str())
            }) else {
                continue;
            };
            if !self.first_time(thread, turn, kind) {
                continue;
            }
            let hook = |action| Hook {
                key: Some(root.key),
                session: thread.clone(),
                writer: String::new(),
                correlation: None,
                action,
                user_input: false,
                label: None,
                tool: None,
                hint: false,
            };
            let kind = match &observation {
                Observation::TurnEnd { .. } => EventKind::Hook(hook(Action::RunEnd)),
                Observation::TurnFailed { limit: true, .. } => {
                    EventKind::Hook(hook(Action::RunLimited))
                }
                Observation::TurnFailed { .. } => EventKind::Hook(hook(Action::RunFailed)),
                Observation::Tokens { total, tokens, .. } => {
                    EventKind::Usage(Usage {
                        at,
                        key: root.key,
                        session: thread.clone(),
                        message: format!("{turn}:{total}"),
                        model: String::new(),
                        tokens: *tokens,
                        cost_micros: None,
                    })
                }
            };
            out.push(Event { at, kind });
        }
        out
    }
}

async fn line<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    buffer: &mut Vec<u8>,
) -> io::Result<Option<Value>> {
    let room = (MAX_LINE + 1).saturating_sub(buffer.len() as u64);
    let mut limited = reader.take(room);
    let n = limited.read_until(b'\n', buffer).await?;
    if n == 0 && buffer.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if buffer.len() as u64 > MAX_LINE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "oversized line"));
    }
    let parsed = serde_json::from_slice(buffer).ok();
    buffer.clear();
    Ok(parsed)
}

fn roots(views: &watch::Receiver<Arc<LiveView>>) -> Vec<Target> {
    views
        .borrow()
        .targets
        .iter()
        .filter(|t| t.harness == Harness::Codex && t.session.is_some())
        .take(MAX_ROOTS)
        .cloned()
        .collect()
}

pub async fn session<R, W>(
    reader: R,
    mut writer: W,
    views: &watch::Receiver<Arc<LiveView>>,
    tx: &mpsc::Sender<Event>,
    observer: &mut Observer,
    poll: Duration,
) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut reader = BufReader::new(reader);
    let mut buffer = Vec::new();
    writer.write_all(&initialize()?).await?;
    tokio::time::timeout(HANDSHAKE, async {
        loop {
            if line(&mut reader, &mut buffer)
                .await?
                .is_some_and(|m| m["id"] == 1 && m.get("method").is_none())
            {
                return Ok::<(), io::Error>(());
            }
        }
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "initialize timed out"))??;
    writer.write_all(&initialized()).await?;
    let mut next_id = 2u64;
    let mut pending: HashMap<u64, String> = HashMap::new();
    let mut ticker = tokio::time::interval(poll);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                pending.clear();
                for root in roots(views) {
                    let Some(thread) = root.session else { continue };
                    if pending.len() >= MAX_PENDING {
                        break;
                    }
                    let params = json!({"threadId": thread, "limit": 1, "sortDirection": "desc", "itemsView": "summary"});
                    writer.write_all(&request(next_id, "thread/turns/list", params)?).await?;
                    pending.insert(next_id, thread);
                    next_id += 1;
                }
            }
            message = line(&mut reader, &mut buffer) => {
                let Some(message) = message? else { continue };
                let now = chrono::Utc::now().timestamp_millis();
                let observed = if message.get("method").is_some() {
                    notification(&message, now)
                } else if let Some(thread) = message["id"].as_u64().and_then(|id| pending.remove(&id)) {
                    turns_result(&thread, &message["result"], now)
                } else {
                    Vec::new()
                };
                for event in observer.events(observed, &roots(views)) {
                    tx.send(event).await.map_err(io::Error::other)?;
                }
            }
        }
    }
}

fn socket() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex"))
        .join("app-server-control/app-server-control.sock")
}

async fn connect(views: &watch::Receiver<Arc<LiveView>>, tx: &mpsc::Sender<Event>, observer: &mut Observer) -> io::Result<()> {
    let binary = std::env::var_os("SWITCHBOARD_CODEX").unwrap_or_else(|| "codex".into());
    let mut child = Command::new(binary)
        .args(["app-server", "proxy"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(io::Error::other("proxy pipes unavailable"));
    };
    session(stdout, stdin, views, tx, observer, POLL).await
}

pub async fn run(mut views: watch::Receiver<Arc<LiveView>>, tx: mpsc::Sender<Event>) {
    let mut observer = Observer::default();
    let mut backoff = Duration::from_secs(2);
    loop {
        if roots(&views).is_empty() || !socket().exists() {
            tokio::select! {
                changed = views.changed() => if changed.is_err() { return; },
                _ = tokio::time::sleep(Duration::from_secs(30)) => {},
            }
            continue;
        }
        let started = tokio::time::Instant::now();
        if connect(&views, &tx, &mut observer).await.is_err() && tx.is_closed() {
            return;
        }
        backoff = if started.elapsed() > Duration::from_secs(60) {
            Duration::from_secs(2)
        } else {
            (backoff * 2).min(Duration::from_secs(60))
        };
        tokio::time::sleep(backoff).await;
    }
}

#[derive(Default)]
pub(crate) struct TitleState {
    pub session: String,
    pub pane: String,
    pub at: i64,
    pub requests: Vec<(i64, Option<String>)>,
}

pub fn title_blocked(title: &str) -> Option<bool> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let title = title.to_lowercase();
    Some(title.contains("action required") || title.contains("waiting for approval"))
}
