use crate::{
    config,
    harness::{Harness, Source},
    model::{
        events::{Event, EventKind},
        live::Target,
    },
    process::{self, ProcessKey},
    sys::{self, ProcState, Stat},
};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    io,
    str::FromStr,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, watch};

pub const HEARTBEAT_MS: i64 = 60_000;
pub const MISSED_HEARTBEATS: i64 = 3;

const NAME_MAX: usize = 32;
const AGENT_MAX: usize = 32;
const SESSION_MAX: usize = 200;
const PREFIXED_MAX: usize = 256;
const COMM_MAX: usize = 15;

const EXPIRY_TICK: Duration = Duration::from_secs(15);
const SCAN_TICK: Duration = Duration::from_secs(5);
const FOCUS_TICK: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub agent: String,
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Show {
        name: String,
        session: Option<Session>,
    },
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Attach {
        pid: i32,
        starttime: u64,
        agent: Option<String>,
        session: Option<String>,
    },
    Detach {
        pid: i32,
    },
}

impl From<Change> for EventKind {
    fn from(change: Change) -> Self {
        match change {
            Change::Attach {
                pid,
                starttime,
                agent,
                session,
            } => EventKind::ReaderAttach {
                pid,
                starttime,
                agent,
                session,
            },
            Change::Detach { pid } => EventKind::ReaderDetach { pid },
        }
    }
}

#[derive(Debug)]
pub struct Report {
    pub pid: i32,
    pub at: i64,
    pub message: Message,
}

fn nullable<'a>(
    object: &'a Map<String, Value>,
    name: &str,
    error: &'static str,
) -> Result<Option<&'a str>, &'static str> {
    match object.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(error),
    }
}

// Built-in harnesses keep their own session ids; provider sessions are keyed `source:id`.
fn session_for(agent: &str, id: &str) -> Result<Session, &'static str> {
    if agent.len() > AGENT_MAX {
        return Err("bad agent");
    }
    if !(1..=SESSION_MAX).contains(&id.len()) || id.chars().any(char::is_control) {
        return Err("bad session");
    }
    let key = if Source::parse(agent).is_some() {
        format!("{agent}:{id}")
    } else if Harness::from_str(agent).is_ok() {
        id.to_owned()
    } else {
        return Err("bad agent");
    };
    if key.len() > PREFIXED_MAX {
        return Err("bad session");
    }
    Ok(Session {
        agent: agent.to_owned(),
        id: key,
    })
}

pub fn parse(object: &Map<String, Value>) -> Result<(Message, Option<i32>), &'static str> {
    let name = object
        .get("reader")
        .and_then(Value::as_str)
        .filter(|name| (1..=NAME_MAX).contains(&name.len()))
        .filter(|name| {
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        })
        .ok_or("bad reader")?;
    let claimed = match object.get("pid") {
        None | Some(Value::Null) => None,
        Some(pid) => Some(
            pid.as_i64()
                .and_then(|pid| i32::try_from(pid).ok())
                .filter(|pid| *pid > 0)
                .ok_or("bad pid")?,
        ),
    };
    match object
        .get("event")
        .and_then(Value::as_str)
        .ok_or("bad event")?
    {
        "close" => Ok((Message::Close, claimed)),
        "show" => {
            let agent = nullable(object, "agent", "bad agent")?;
            let id = nullable(object, "session", "bad session")?;
            let session = match (agent, id) {
                (None, None) => None,
                (Some(agent), Some(id)) => Some(session_for(agent, id)?),
                _ => return Err("agent and session come together"),
            };
            Ok((
                Message::Show {
                    name: name.to_owned(),
                    session,
                },
                claimed,
            ))
        }
        _ => Err("bad event"),
    }
}

// The kernel names the sender on Linux; elsewhere the payload has to.
pub fn resolve_pid(kernel: Option<i32>, claimed: Option<i32>) -> Option<i32> {
    if cfg!(target_os = "linux") {
        let _ = claimed;
        return kernel;
    }
    let _ = kernel;
    claimed
}

struct Entry {
    name: String,
    starttime: u64,
    session: Option<Session>,
    since: i64,
    last: i64,
}

#[derive(Default)]
pub struct Readers {
    map: BTreeMap<i32, Entry>,
}

impl Readers {
    pub fn show(
        &mut self,
        pid: i32,
        starttime: u64,
        name: &str,
        session: Option<Session>,
        at: i64,
    ) -> Vec<Change> {
        let mut out = Vec::new();
        if self
            .map
            .get(&pid)
            .is_some_and(|entry| entry.starttime != starttime)
        {
            out.extend(self.remove(pid));
        }
        let entry = self.map.entry(pid).or_insert_with(|| Entry {
            name: name.to_owned(),
            starttime,
            session: None,
            since: at,
            last: at,
        });
        entry.last = at;
        entry.name = name.to_owned();
        if entry.session == session {
            return out;
        }
        entry.since = at;
        entry.session = session.clone();
        out.push(match session {
            Some(session) => Change::Attach {
                pid,
                starttime,
                agent: Some(session.agent),
                session: Some(session.id),
            },
            None => Change::Detach { pid },
        });
        out
    }

    pub fn close(&mut self, pid: i32) -> Vec<Change> {
        self.remove(pid)
    }

    pub fn died(&mut self, pid: i32, starttime: u64) -> Vec<Change> {
        if self
            .map
            .get(&pid)
            .is_none_or(|entry| entry.starttime != starttime)
        {
            return Vec::new();
        }
        self.remove(pid)
    }

    pub fn expire(&mut self, now: i64) -> Vec<Change> {
        let silent: Vec<i32> = self
            .map
            .iter()
            .filter(|(_, entry)| now - entry.last > MISSED_HEARTBEATS * HEARTBEAT_MS)
            .map(|(pid, _)| *pid)
            .collect();
        silent
            .into_iter()
            .flat_map(|pid| self.remove(pid))
            .collect()
    }

    fn remove(&mut self, pid: i32) -> Vec<Change> {
        match self.map.remove(&pid) {
            Some(entry) if entry.session.is_some() => vec![Change::Detach { pid }],
            _ => Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub pid: i32,
    pub starttime: u64,
    pub name: String,
    pub since: i64,
}

fn same_comm(actual: &str, configured: &str) -> bool {
    actual == configured || actual == configured.chars().take(COMM_MAX).collect::<String>()
}

pub fn discover(
    stats: &[Stat],
    configured: &[config::Reader],
    mine: impl Fn(i32) -> bool,
    started: impl Fn(u64) -> Option<i64>,
) -> Vec<Found> {
    stats
        .iter()
        .filter(|stat| !matches!(stat.state, ProcState::Dead | ProcState::Zombie))
        .filter_map(|stat| {
            let reader = configured
                .iter()
                .find(|reader| same_comm(&stat.comm, &reader.comm))?;
            mine(stat.pid).then(|| Found {
                pid: stat.pid,
                starttime: stat.starttime,
                name: reader.name.clone(),
                since: started(stat.starttime).unwrap_or_default(),
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub pid: i32,
    pub name: String,
    pub session: Option<String>,
    pub since: i64,
    pub focused: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub rows: Vec<Row>,
}

impl Snapshot {
    pub fn build(known: &Readers, found: &[Found], focused: Option<i32>) -> Self {
        let mut rows: Vec<Row> = known
            .map
            .iter()
            .map(|(pid, entry)| Row {
                pid: *pid,
                name: entry.name.clone(),
                session: entry.session.as_ref().map(|session| session.id.clone()),
                since: entry.since,
                focused: focused == Some(*pid),
            })
            .collect();
        rows.extend(
            found
                .iter()
                .filter(|f| !known.map.contains_key(&f.pid))
                .map(|f| Row {
                    pid: f.pid,
                    name: f.name.clone(),
                    session: None,
                    since: f.since,
                    focused: focused == Some(f.pid),
                }),
        );
        Self { rows }
    }
}

fn reader_json(row: &Row) -> Value {
    json!({"pid": row.pid, "name": row.name, "since": row.since, "focused": row.focused})
}

pub fn annotate(json: &mut Value, targets: &[Target], snapshot: &Snapshot) {
    let sessions: HashSet<&str> = targets
        .iter()
        .filter_map(|t| t.session.as_deref())
        .collect();
    if let Some(rows) = json["targets"].as_array_mut() {
        for (row, target) in rows.iter_mut().zip(targets) {
            let attached: Vec<Value> = snapshot
                .rows
                .iter()
                .filter(|reader| reader.session.is_some() && reader.session == target.session)
                .map(reader_json)
                .collect();
            row["readers"] = attached.into();
        }
    }
    let loose: Vec<Value> = snapshot
        .rows
        .iter()
        .filter(|reader| {
            reader
                .session
                .as_deref()
                .is_none_or(|session| !sessions.contains(session))
        })
        .map(reader_json)
        .collect();
    json["unattached_readers"] = loose.into();
}

pub fn parse_pid(text: &str) -> io::Result<i32> {
    text.parse::<i32>()
        .ok()
        .filter(|pid| *pid > 0)
        .ok_or_else(|| io::Error::other("focus-reader PID"))
}

pub fn focus_requests(pid: i32) -> [String; 2] {
    [
        format!("eval hl.dispatch(hl.dsp.focus({{ window = \"pid:{pid}\" }}))"),
        format!("dispatch focuswindow pid:{pid}"),
    ]
}

#[cfg(target_os = "linux")]
pub async fn focus(pid: i32) -> io::Result<()> {
    let [lua, legacy] = focus_requests(pid);
    if crate::wm::hyprland_request(&lua).await?.trim_ascii() == b"ok" {
        return Ok(());
    }
    let reply = crate::wm::hyprland_request(&legacy).await?;
    if reply.trim_ascii() == b"ok" {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "hyprland focus failed: {}",
        String::from_utf8_lossy(&reply).trim()
    )))
}

#[cfg(not(target_os = "linux"))]
pub async fn focus(_pid: i32) -> io::Result<()> {
    Err(io::Error::other("focus-reader needs Hyprland"))
}

#[cfg(target_os = "linux")]
async fn active_pid() -> Option<i32> {
    let reply = crate::wm::hyprland_request("j/activewindow").await.ok()?;
    let window: Value = serde_json::from_slice(&reply).ok()?;
    i32::try_from(window["pid"].as_i64()?).ok()
}

#[cfg(not(target_os = "linux"))]
async fn active_pid() -> Option<i32> {
    None
}

async fn watch_death(key: ProcessKey, watch: sys::ExitWatch, deaths: mpsc::Sender<ProcessKey>) {
    if watch.readable().await.is_ok() {
        let _ = deaths.send(key).await;
    }
}

async fn scan(configured: Vec<config::Reader>) -> Vec<Found> {
    tokio::task::spawn_blocking(move || {
        let now = chrono::Utc::now().timestamp_millis();
        let owner = rustix::process::getuid().as_raw();
        discover(
            &sys::recent(sys::RECENT),
            &configured,
            |pid| sys::uid(pid) == Some(owner),
            |starttime| sys::started_ms(starttime).or(Some(now)),
        )
    })
    .await
    .unwrap_or_default()
}

pub async fn run(
    mut reports: mpsc::Receiver<Report>,
    events: mpsc::Sender<Event>,
    snapshot: watch::Sender<Arc<Snapshot>>,
    configured: Vec<config::Reader>,
) {
    let mut known = Readers::default();
    let mut found: Vec<Found> = Vec::new();
    let mut focused: Option<i32> = None;
    let mut watched: HashSet<ProcessKey> = HashSet::new();
    let (deaths_tx, mut deaths) = mpsc::channel::<ProcessKey>(16);
    let mut expiry = tokio::time::interval(EXPIRY_TICK);
    let mut scanning = tokio::time::interval(SCAN_TICK);
    let mut looking = tokio::time::interval(FOCUS_TICK);
    loop {
        let changes = tokio::select! {
            report = reports.recv() => {
                let Some(report) = report else { return };
                match report.message {
                    Message::Close => known.close(report.pid),
                    Message::Show { name, session } => {
                        let Some(key) = process::key_for_pid(report.pid) else { continue };
                        if !watched.contains(&key)
                            && let Some(watch) = process::open_watch(key)
                        {
                            watched.insert(key);
                            tokio::spawn(watch_death(key, watch, deaths_tx.clone()));
                        }
                        known.show(report.pid, key.starttime, &name, session, report.at)
                    }
                }
            }
            Some(key) = deaths.recv() => {
                watched.remove(&key);
                known.died(key.pid, key.starttime)
            }
            _ = expiry.tick() => known.expire(chrono::Utc::now().timestamp_millis()),
            _ = scanning.tick(), if !configured.is_empty() => {
                found = scan(configured.clone()).await;
                Vec::new()
            }
            _ = looking.tick() => {
                focused = match known.is_empty() && found.is_empty() {
                    true => None,
                    false => active_pid().await,
                };
                Vec::new()
            }
        };
        for change in changes {
            if events.send(Event::now(change.into())).await.is_err() {
                return;
            }
        }
        let next = Snapshot::build(&known, &found, focused);
        snapshot.send_if_modified(|current| {
            if **current == next {
                return false;
            }
            *current = Arc::new(next);
            true
        });
    }
}
