use crate::status::Status;
use super::{JsonRpcTransport, WebSocketTransport, initialize, initialized, request};
use crate::{
    events::{Event, EventKind},
    harness::Harness,
    live::{LiveView, Target},
    agents::AgentKey,
    process::{self, ProcessKey},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io,
    net::SocketAddr,
    path::Path,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, watch};

const MAX_THREADS: usize = 128;
const MAX_BUFFER: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct State {
    pub key: AgentKey,
    pub session: String,
    pub previous: Option<String>,
    pub since: i64,
    pub status: crate::status::Status,
    pub user_input: bool,
}

#[derive(Default)]
pub struct Pending(VecDeque<Event>);

impl Pending {
    pub fn push(&mut self, event: Event) {
        if self.0.len() == MAX_BUFFER {
            self.0.pop_front();
        }
        self.0.push_back(event);
    }

    pub fn take(&mut self, session: &str, since: i64) -> Vec<Event> {
        let mut out = Vec::new();
        self.0.retain(|event| {
            if matches!(&event.kind, EventKind::Hook(h) if h.session == session) {
                if event.at >= since {
                    out.push(event.clone());
                }
                false
            } else {
                true
            }
        });
        out
    }
}

pub fn endpoint(status: &Value) -> Option<SocketAddr> {
    if status["name"] != "codex_tui" || status["runtimeStatus"] != "connected" {
        return None;
    }
    let origin = status["httpOrigin"].as_str()?;
    let address: SocketAddr = origin.strip_prefix("http://")?.parse().ok()?;
    (address.ip().is_loopback() && address.port() != 0).then_some(address)
}

pub fn status(thread: &Value) -> Option<Status> {
    match thread["status"]["type"].as_str()? {
        "idle" => Some(Status::Idle),
        "active" => {
            let flags = thread["status"]["activeFlags"].as_array()?;
            if flags
                .iter()
                .any(|f| !matches!(f.as_str(), Some("waitingOnApproval" | "waitingOnUserInput")))
            {
                return None;
            }
            Some(if flags.is_empty() { Status::Working } else { Status::Permission })
        }
        _ => None,
    }
}

pub fn unique(attachments: &[(String, AgentKey)]) -> Vec<(String, AgentKey)> {
    let mut owners: HashMap<AgentKey, HashSet<&str>> = HashMap::new();
    for (thread, key) in attachments {
        owners.entry(*key).or_default().insert(thread);
    }
    attachments
        .iter()
        .filter(|(_, key)| owners[key].len() == 1)
        .cloned()
        .collect()
}

fn listening(path: &Path, address: SocketAddr) -> io::Result<HashSet<u64>> {
    let mut out = HashSet::new();
    for line in std::fs::read_to_string(path)?.lines().skip(1) {
        let columns: Vec<_> = line.split_whitespace().collect();
        if columns.len() < 10 || columns[3] != "0A" {
            continue;
        }
        let Some((host, port)) = columns[1].split_once(':') else {
            continue;
        };
        if u16::from_str_radix(port, 16).ok() != Some(address.port()) {
            continue;
        }
        let expected = match address.ip() {
            std::net::IpAddr::V4(ip) => format!("{:08X}", u32::from_ne_bytes(ip.octets())),
            std::net::IpAddr::V6(ip) => ip
                .octets()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| format!("{:08X}", u32::from_ne_bytes(*c)))
                .collect::<String>(),
        };
        if host != expected
            || columns[7].parse::<u32>().ok() != Some(rustix::process::getuid().as_raw())
        {
            continue;
        }
        if let Ok(inode) = columns[9].parse() {
            out.insert(inode);
        }
    }
    Ok(out)
}

pub fn owner(address: SocketAddr, targets: &[Target]) -> io::Result<Option<AgentKey>> {
    let path = if address.is_ipv4() {
        "/proc/net/tcp"
    } else {
        "/proc/net/tcp6"
    };
    let inodes = listening(Path::new(path), address)?;
    let mut found = HashSet::new();
    for target in targets.iter().filter(|t| t.harness == Harness::Codex) {
        let Some(key) = target.key.process() else {
            continue;
        };
        if !live(key) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", key.pid)) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(link) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let text = link.to_string_lossy();
            if text
                .strip_prefix("socket:[")
                .and_then(|s| s.strip_suffix(']'))
                .and_then(|s| s.parse::<u64>().ok())
                .is_some_and(|n| inodes.contains(&n))
            {
                found.insert(target.key);
            }
        }
    }
    Ok((found.len() == 1).then(|| *found.iter().next().unwrap()))
}

pub fn live(key: ProcessKey) -> bool {
    process::snapshot(key, &[]).is_some_and(|p| p.harness == Harness::Codex)
        && crate::sys::uid(key.pid) == Some(rustix::process::getuid().as_raw())
        && crate::sys::cmdline(key.pid).is_some_and(|args| process::interactive(Harness::Codex, &args))
}

struct Client<T> {
    transport: T,
    next: u64,
    ambiguous: Vec<String>,
}

impl<T: JsonRpcTransport> Client<T> {
    async fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        let id = self.next;
        self.next += 1;
        let bytes = request(id, method, params)?;
        tokio::time::timeout(TIMEOUT, async {
            self.transport.send(&bytes).await?;
            loop {
                let Some(message) = self.transport.receive().await? else {
                    continue;
                };
                if message["id"] == id && message.get("method").is_none() {
                    return Ok(message);
                }
            }
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, method.to_owned()))?
    }

    async fn loaded(&mut self) -> io::Result<Vec<String>> {
        let mut threads = Vec::new();
        let mut cursor = Value::Null;
        let mut cursors = HashSet::new();
        loop {
            let reply = self
                .call(
                    "thread/loaded/list",
                    json!({"cursor":cursor,"limit":MAX_THREADS}),
                )
                .await?;
            let data = reply["result"]["data"]
                .as_array()
                .ok_or_else(|| io::Error::other(format!("loaded threads: {reply}")))?;
            for thread in data {
                let id = super::identifier(thread)
                    .ok_or_else(|| io::Error::other("invalid loaded thread"))?;
                threads.push(id);
            }
            if threads.len() > MAX_THREADS {
                return Err(io::Error::other("too many loaded Codex threads"));
            }
            cursor = reply["result"]["nextCursor"].clone();
            if cursor.is_null() {
                break;
            }
            if !cursors.insert(cursor.to_string()) {
                return Err(io::Error::other("repeated loaded-thread cursor"));
            }
        }
        threads.sort();
        threads.dedup();
        Ok(threads)
    }

    async fn attachment(&mut self, thread: &str) -> io::Result<Option<SocketAddr>> {
        let reply = self
            .call(
                "mcpServerStatus/list",
                json!({"threadId":thread,"serverName":"codex_tui","detail":"toolsAndAuthOnly"}),
            )
            .await?;
        if reply["error"]["message"]
            .as_str()
            .is_some_and(|s| s.starts_with("thread not found:"))
        {
            return Ok(None);
        }
        let data = reply["result"]["data"]
            .as_array()
            .ok_or_else(|| io::Error::other(format!("MCP status: {}", reply["error"])))?;
        if !reply["result"]["nextCursor"].is_null() {
            return Err(io::Error::other("incomplete MCP status"));
        }
        Ok((data.len() == 1).then(|| endpoint(&data[0])).flatten())
    }

    async fn scan(
        &mut self,
        views: &watch::Receiver<Arc<LiveView>>,
        tx: &mpsc::Sender<Event>,
    ) -> io::Result<()> {
        let targets = views.borrow().targets.clone();
        let threads = self.loaded().await?;
        let mut attachments = Vec::new();
        let mut addresses = HashMap::new();
        for thread in &threads {
            if let Some(address) = self.attachment(thread).await? {
                let roots = targets.clone();
                if let Some(key) = tokio::task::spawn_blocking(move || owner(address, &roots))
                    .await
                    .map_err(io::Error::other)??
                {
                    attachments.push((thread.clone(), key));
                    addresses.insert(thread.clone(), address);
                }
            }
        }
        let since = chrono::Utc::now().timestamp_millis();
        let unique = unique(&attachments);
        let mut ambiguous: Vec<_> = attachments
            .iter()
            .filter(|a| !unique.contains(a))
            .map(|(s, _)| s.clone())
            .collect();
        ambiguous.sort();
        if !ambiguous.is_empty() && ambiguous != self.ambiguous {
            eprintln!(
                "switchboard: Codex recovery: several loaded threads share a terminal; leaving its binding unchanged"
            );
        }
        self.ambiguous = ambiguous;
        let mut updates = Vec::new();
        for (session, key) in unique {
            let Some(root) = targets.iter().find(|r| r.key == key) else {
                continue;
            };
            if self.attachment(&session).await? != Some(addresses[&session]) {
                continue;
            }
            let at = chrono::Utc::now().timestamp_millis();
            let reply = self
                .call(
                    "thread/read",
                    json!({"threadId":session,"includeTurns":false}),
                )
                .await?;
            let Some(status) = status(&reply["result"]["thread"]) else {
                continue;
            };
            if root.session.as_ref() == Some(&session)
                && (root.status == status || (root.status == Status::Limited && status == Status::Idle))
            {
                continue;
            }
            updates.push((
                addresses[&session],
                Event {
                    at,
                    kind: EventKind::CodexState(State {
                        key,
                        session,
                        previous: root.session.clone(),
                        since,
                        status,
                        user_input: reply["result"]["thread"]["status"]["activeFlags"]
                            .as_array()
                            .is_some_and(|flags| {
                                flags.iter().any(|flag| flag == "waitingOnUserInput")
                            }),
                    }),
                },
            ));
        }
        if self.loaded().await? != threads {
            return Ok(());
        }
        for (address, event) in updates {
            let EventKind::CodexState(state) = &event.kind else {
                unreachable!()
            };
            if self.attachment(&state.session).await? != Some(address) {
                continue;
            }
            let current = views.borrow().targets.clone();
            let state_key = state.key;
            if tokio::task::spawn_blocking(move || owner(address, &current))
                .await
                .map_err(io::Error::other)??
                != Some(state_key)
            {
                continue;
            }
            if state.previous.as_ref() != Some(&state.session) {
                eprintln!(
                    "switchboard: Codex recovery: thread {} belongs to PID {}",
                    state.session, state.key.parts().0
                );
            }
            tx.send(event).await.map_err(io::Error::other)?;
        }
        Ok(())
    }
}

pub async fn run(mut views: watch::Receiver<Arc<LiveView>>, tx: mpsc::Sender<Event>) {
    let mut backoff = Duration::from_secs(2);
    loop {
        if !views
            .borrow()
            .targets
            .iter()
            .any(|r| r.harness == Harness::Codex)
        {
            tokio::select! {
                _ = tx.closed() => return,
                result = views.changed() => if result.is_err() { return },
            }
            continue;
        }
        let result = async {
            let websocket = super::websocket().await?;
            let mut client = Client { transport: WebSocketTransport(websocket), next: 1, ambiguous: Vec::new() };
            let init: Value = serde_json::from_slice(&initialize()?).map_err(io::Error::other)?;
            let reply = client.call("initialize", init["params"].clone()).await?;
            if reply.get("error").is_some() { return Err(io::Error::other(format!("initialize: {}", reply["error"]))); }
            client.transport.send(&initialized()).await?;
            loop {
                tokio::select! {
                    _ = tx.closed() => return Ok(()),
                    result = tokio::time::timeout(Duration::from_secs(30), client.scan(&views, &tx)) => result.map_err(io::Error::other)??,
                }
                backoff = Duration::from_secs(2);
                tokio::select! {
                    _ = tx.closed() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {},
                }
            }
        }.await;
        if tx.is_closed() {
            return;
        }
        if let Err(error) = result {
            eprintln!(
                "switchboard: Codex recovery: {error}; retry in {}s",
                backoff.as_secs()
            );
        }
        tokio::select! {
            _ = tx.closed() => return,
            _ = tokio::time::sleep(backoff) => {},
        }
        backoff = (backoff * 2).min(Duration::from_secs(60));
    }
}
