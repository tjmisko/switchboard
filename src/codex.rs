//! Codex app-server observer

use crate::{
    harness::Harness,
    model::events::{Action, Event, EventKind, Hook, Usage},
    model::live::{LiveView, Target},
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io,
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, watch},
};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

pub mod paths;
pub mod recovery;
pub mod rollout;
pub mod titles;

const MAX_LINE: u64 = 1024 * 1024;
const MAX_ID: usize = 200;
const MAX_ROOTS: usize = 16;
const MAX_PENDING: usize = 64;
const MAX_REMEMBERED: usize = 4096;
const HANDSHAKE: Duration = Duration::from_secs(5);
const POLL: Duration = Duration::from_secs(5);

// Native hook names, as hooks from older installs still pass them.
pub const HOOK_ALIASES: [(&str, &str); 6] = [
    ("UserPromptSubmit", "RunStart"),
    ("Stop", "RunEnd"),
    ("Interrupt", "RunInterrupted"),
    ("PermissionRequest", "AttentionRaise"),
    ("PreToolUse", "ToolStart"),
    ("PostToolUse", "ToolEnd"),
];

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
    matches!(
        method,
        "initialize"
            | "thread/turns/list"
            | "thread/read"
            | "thread/loaded/list"
            | "mcpServerStatus/list"
    )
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

pub fn limit(info: &Value) -> bool {
    let tag = match info {
        Value::String(tag) => tag.as_str(),
        Value::Object(map) if map.len() == 1 => map.keys().next().map_or("", String::as_str),
        _ => return false,
    };
    tag.replace('_', "")
        .eq_ignore_ascii_case("usagelimitexceeded")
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
            limit: limit(&turn["error"]["codexErrorInfo"]),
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
    identities: HashMap<String, (Option<String>, String)>,
}

impl Observer {
    pub fn identify(&mut self, thread: &str, read: &Value) {
        if !read.is_object() {
            return;
        }
        if self.identities.len() >= MAX_REMEMBERED {
            self.identities.clear();
        }
        self.identities
            .insert(thread.to_owned(), recovery::identity(read));
    }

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
            let identity = self.identities.get(thread.as_str());
            let model = identity.and_then(|i| i.0.clone());
            let provider = identity.map(|i| i.1.clone());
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
                model: model.clone(),
                provider: provider.clone(),
                agent_type: None,
            };
            let kind = match &observation {
                Observation::TurnEnd { .. } => EventKind::Hook(hook(Action::RunEnd)),
                Observation::TurnFailed { limit: true, .. } => {
                    EventKind::Hook(hook(Action::RunLimited))
                }
                Observation::TurnFailed { .. } => EventKind::Hook(hook(Action::RunFailed)),
                Observation::Tokens { total, tokens, .. } => EventKind::Usage(Usage {
                    at,
                    key: root.key,
                    session: thread.clone(),
                    message: format!("{turn}:{total}"),
                    child: None,
                    model: model.unwrap_or_default(),
                    provider,
                    tokens: *tokens,
                    cost_micros: None,
                }),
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
    writer: W,
    views: &watch::Receiver<Arc<LiveView>>,
    tx: &mpsc::Sender<Event>,
    observer: &mut Observer,
    poll: Duration,
) -> io::Result<()>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    session_transport(
        JsonLineTransport {
            reader: BufReader::new(reader),
            writer,
            buffer: Vec::new(),
        },
        views,
        tx,
        observer,
        poll,
    )
    .await
}

trait JsonRpcTransport {
    async fn send(&mut self, message: &[u8]) -> io::Result<()>;
    async fn receive(&mut self) -> io::Result<Option<Value>>;
}

struct JsonLineTransport<R, W> {
    reader: BufReader<R>,
    writer: W,
    buffer: Vec<u8>,
}

impl<R, W> JsonRpcTransport for JsonLineTransport<R, W>
where
    R: AsyncRead + Unpin + Send,
    W: AsyncWrite + Unpin + Send,
{
    async fn send(&mut self, message: &[u8]) -> io::Result<()> {
        self.writer.write_all(message).await
    }

    async fn receive(&mut self) -> io::Result<Option<Value>> {
        line(&mut self.reader, &mut self.buffer).await
    }
}

struct WebSocketTransport<S>(WebSocketStream<S>);

impl<S> JsonRpcTransport for WebSocketTransport<S>
where
    S: AsyncRead + AsyncWrite + Unpin + Send,
{
    async fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let text = std::str::from_utf8(message)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        self.0
            .send(Message::Text(text.into()))
            .await
            .map_err(io::Error::other)
    }

    async fn receive(&mut self) -> io::Result<Option<Value>> {
        loop {
            match self.0.next().await {
                Some(Ok(Message::Text(text))) => return Ok(serde_json::from_str(&text).ok()),
                Some(Ok(Message::Binary(bytes))) => return Ok(serde_json::from_slice(&bytes).ok()),
                Some(Ok(Message::Ping(_))) => self.0.flush().await.map_err(io::Error::other)?,
                Some(Ok(Message::Pong(_) | Message::Frame(_))) => continue,
                Some(Ok(Message::Close(_))) | None => {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                Some(Err(error)) => return Err(io::Error::other(error)),
            }
        }
    }
}

async fn session_transport<T>(
    mut transport: T,
    views: &watch::Receiver<Arc<LiveView>>,
    tx: &mpsc::Sender<Event>,
    observer: &mut Observer,
    poll: Duration,
) -> io::Result<()>
where
    T: JsonRpcTransport + Send,
{
    transport.send(&initialize()?).await?;
    tokio::time::timeout(HANDSHAKE, async {
        loop {
            if let Some(message) = transport.receive().await?
                && message["id"] == 1
                && message.get("method").is_none()
            {
                if message.get("error").is_some() {
                    return Err(io::Error::other(format!(
                        "initialize: {}",
                        message["error"]
                    )));
                }
                return Ok::<(), io::Error>(());
            }
        }
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "initialize timed out"))??;
    transport.send(&initialized()).await?;
    let mut next_id = 2u64;
    let mut pending: HashMap<u64, String> = HashMap::new();
    let mut reading: HashMap<u64, String> = HashMap::new();
    let mut ticker = tokio::time::interval(poll);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                pending.clear();
                reading.clear();
                for root in roots(views) {
                    let Some(thread) = root.session else { continue };
                    if pending.len() >= MAX_PENDING {
                        break;
                    }
                    let params = json!({"threadId": thread, "limit": 1, "sortDirection": "desc", "itemsView": "full"});
                    transport.send(&request(next_id, "thread/turns/list", params)?).await?;
                    pending.insert(next_id, thread.clone());
                    next_id += 1;
                    let params = json!({"threadId": thread, "includeTurns": false});
                    transport.send(&request(next_id, "thread/read", params)?).await?;
                    reading.insert(next_id, thread);
                    next_id += 1;
                }
            }
            message = transport.receive() => {
                let Some(message) = message? else { continue };
                let now = chrono::Utc::now().timestamp_millis();
                let observed = if message.get("method").is_some() {
                    notification(&message, now)
                } else if let Some(thread) = message["id"].as_u64().and_then(|id| reading.remove(&id)) {
                    observer.identify(&thread, &message["result"]["thread"]);
                    Vec::new()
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

#[cfg(unix)]
fn socket() -> std::path::PathBuf {
    paths::home().join("app-server-control/app-server-control.sock")
}

/// Whether an app server may be there to connect to.
#[cfg(unix)]
fn reachable() -> bool {
    socket().exists()
}

// WINDOWS-TODO(W6): Windows has no control socket; the stdio proxy is tried
// whenever a Codex session is live. Confirm `codex app-server proxy` on Windows.
#[cfg(windows)]
fn reachable() -> bool {
    true
}

/// The program whose `app-server proxy` speaks JSON-RPC on stdio. Unix connects
/// to the control socket unless `SWITCHBOARD_CODEX` names one.
fn proxy() -> Option<std::ffi::OsString> {
    let configured = std::env::var_os("SWITCHBOARD_CODEX");
    #[cfg(windows)]
    let configured = configured.or_else(|| Some("codex".into()));
    configured
}

async fn connect(
    views: &watch::Receiver<Arc<LiveView>>,
    tx: &mpsc::Sender<Event>,
    observer: &mut Observer,
) -> io::Result<()> {
    if let Some(binary) = proxy() {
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
        return session(stdout, stdin, views, tx, observer, POLL).await;
    }
    let websocket = websocket().await?;
    session_transport(WebSocketTransport(websocket), views, tx, observer, POLL).await
}

// WINDOWS-TODO(W6): find how Codex exposes its app-server control endpoint on Windows.
#[cfg(windows)]
async fn websocket() -> io::Result<WebSocketStream<tokio::io::DuplexStream>> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(unix)]
async fn websocket() -> io::Result<WebSocketStream<tokio::net::UnixStream>> {
    tokio::time::timeout(HANDSHAKE, async {
        let stream = tokio::net::UnixStream::connect(socket()).await?;
        let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(MAX_LINE as usize))
            .max_frame_size(Some(MAX_LINE as usize));
        let (websocket, _) =
            tokio_tungstenite::client_async_with_config("ws://localhost/rpc", stream, Some(config))
                .await
                .map_err(io::Error::other)?;
        Ok(websocket)
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "WebSocket handshake timed out"))?
}

pub async fn run(mut views: watch::Receiver<Arc<LiveView>>, tx: mpsc::Sender<Event>) {
    let mut observer = Observer::default();
    let mut backoff = Duration::from_secs(2);
    loop {
        if roots(&views).is_empty() || !reachable() {
            tokio::select! {
                changed = views.changed() => if changed.is_err() { return; },
                _ = tokio::time::sleep(Duration::from_secs(30)) => {},
            }
            continue;
        }
        let started = tokio::time::Instant::now();
        if let Err(error) = connect(&views, &tx, &mut observer).await {
            if tx.is_closed() {
                return;
            }
            eprintln!(
                "switchboard: Codex observer: {error}; retry in {}s",
                backoff.as_secs()
            );
        }
        backoff = if started.elapsed() > Duration::from_secs(60) {
            Duration::from_secs(2)
        } else {
            (backoff * 2).min(Duration::from_secs(60))
        };
        tokio::time::sleep(backoff).await;
    }
}

pub fn title_blocked(title: &str) -> Option<bool> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let title = title.to_lowercase();
    Some(title.contains("action required") || title.contains("waiting for approval"))
}

pub fn summary_turn(value: &Value) -> Option<(&'static str, String)> {
    let payload = &value["payload"];
    if value["type"] != "response_item" || payload["type"] != "message" {
        return None;
    }
    let role = match payload["role"].as_str()? {
        "user" => "User",
        "assistant" => "Assistant",
        _ => return None,
    };
    Some((
        role,
        crate::summary::text_parts(&payload["content"], &["input_text", "output_text", "text"]),
    ))
}
