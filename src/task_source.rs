//! Reads the service tasks a source lists for each session.

use crate::model::events::{Event, EventKind, SourceTask};
use crate::model::tasks::{Role, ServiceState};
use serde_json::Value;
use std::{io::Read, os::unix::fs::MetadataExt, path::PathBuf, time::Duration};
use tokio::sync::mpsc;

pub const MAX_BYTES: u64 = 256 * 1024;
const MAX_TASKS: usize = 512;
const MAX_TEXT: usize = 256;
const RESEND: Duration = Duration::from_secs(5);

#[cfg(target_os = "macos")]
pub const POLL: Duration = Duration::from_secs(5);
#[cfg(not(target_os = "macos"))]
pub const POLL: Duration = Duration::from_secs(1);

pub fn parse(bytes: &[u8]) -> Option<Vec<SourceTask>> {
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let file: Value = serde_json::from_slice(bytes).ok()?;
    if file.get("v").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    if file.get("available").and_then(Value::as_bool) == Some(false) {
        return Some(Vec::new());
    }
    let tasks = file.get("tasks")?.as_array()?;
    Some(tasks.iter().take(MAX_TASKS).filter_map(entry).collect())
}

fn text(entry: &Value, name: &str) -> Option<String> {
    let text = entry.get(name)?.as_str()?;
    if text.is_empty() || text.len() > MAX_TEXT || text.chars().any(char::is_control) {
        return None;
    }
    Some(text.to_owned())
}

fn state(name: &str) -> Option<ServiceState> {
    match name {
        "starting" => Some(ServiceState::Starting),
        "ready" => Some(ServiceState::Ready),
        "stopping" => Some(ServiceState::Stopping),
        "exited" => Some(ServiceState::Exited),
        "failed" => Some(ServiceState::Failed),
        _ => None,
    }
}

fn role(name: &str) -> Option<Role> {
    match name {
        "service" => Some(Role::Service),
        "work" => Some(Role::Work),
        _ => None,
    }
}

fn entry(entry: &Value) -> Option<SourceTask> {
    let session = match entry.get("session") {
        None | Some(Value::Null) => None,
        Some(_) => Some(text(entry, "session").filter(|id| crate::transcript::safe_id(id))?),
    };
    let agent_pid = entry
        .get("agent_pid")
        .and_then(Value::as_i64)
        .and_then(|pid| i32::try_from(pid).ok());
    if session.is_none() && agent_pid.is_none() {
        return None;
    }
    Some(SourceTask {
        id: text(entry, "id")?,
        name: text(entry, "name")?,
        session,
        agent_pid,
        role: match entry.get("role") {
            None => Role::Service,
            Some(name) => role(name.as_str()?)?,
        },
        command: entry
            .get("command")
            .and_then(Value::as_str)
            .map(crate::transcript::task_command),
        start: entry.get("start").and_then(Value::as_i64)?,
        port: entry
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok()),
        state: state(entry.get("state")?.as_str()?)?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    ino: u64,
    mtime: (i64, i64),
    len: u64,
}

fn stamp(path: &std::path::Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        ino: meta.ino(),
        mtime: (meta.mtime(), meta.mtime_nsec()),
        len: meta.len(),
    })
}

fn read(path: &std::path::Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

pub async fn run(source: String, path: PathBuf, events: mpsc::Sender<Event>, every: Duration) {
    let mut last: Option<Stamp> = None;
    let mut listed: Vec<SourceTask> = Vec::new();
    let mut sent = std::time::Instant::now();
    loop {
        let now = stamp(&path);
        let mut send = false;
        if now != last {
            last = now;
            let next = match now {
                None => Some(Vec::new()),
                Some(_) => read(&path).and_then(|bytes| parse(&bytes)),
            };
            if let Some(next) = next {
                send = !listed.is_empty() || !next.is_empty();
                listed = next;
            }
        }
        if !listed.is_empty() && sent.elapsed() >= RESEND {
            send = true;
        }
        if send {
            sent = std::time::Instant::now();
            let tasks = EventKind::SourceTasks {
                source: source.clone(),
                tasks: listed.clone(),
            };
            if events.send(Event::now(tasks)).await.is_err() {
                return;
            }
        }
        tokio::time::sleep(every).await;
    }
}
