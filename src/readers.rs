//! Reader windows and reader sessions.

use crate::{
    config,
    harness::Source,
    model::{
        events::{Event, EventKind},
        live::Target,
    },
    process::{self, ProcessKey},
    reader_wire::Kind,
    sys::{self, ProcState, Stat},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    io,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{mpsc, watch};

pub const HEARTBEAT_MS: i64 = 60_000;
pub const MISSED_HEARTBEATS: i64 = 3;

const UNNAMED: &str = "reader";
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
pub enum Change {
    Attach {
        pid: i32,
        starttime: u64,
        window: u32,
        resource: String,
        title: String,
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
                window,
                resource,
                title,
                agent,
                session,
            } => EventKind::ReaderAttach {
                pid,
                starttime,
                window,
                resource,
                title,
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
    pub window: u32,
    pub kind: Kind,
}

// Built-in harnesses keep their own session ids; reported sessions are keyed `source:id`.
pub fn session_for(agent: &str, id: &str) -> Option<Session> {
    if id.is_empty() || id.chars().any(char::is_control) {
        return None;
    }
    let key = match Source::parse(agent) {
        Some(_) => format!("{agent}:{id}"),
        None => id.to_owned(),
    };
    (key.len() <= PREFIXED_MAX).then(|| Session {
        agent: agent.to_owned(),
        id: key,
    })
}

// The kernel names the sender on Linux and must agree with the header; elsewhere the header is trusted.
pub fn resolve_pid(kernel: Option<i32>, claimed: i32) -> Option<i32> {
    if cfg!(target_os = "linux") {
        return kernel.filter(|pid| *pid == claimed);
    }
    let _ = kernel;
    Some(claimed)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Window {
    page: String,
    title: String,
    session: Option<Session>,
    focused: bool,
    since: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Attached {
    window: u32,
    page: String,
    session: String,
}

struct Entry {
    starttime: u64,
    windows: BTreeMap<u32, Window>,
    attached: Option<Attached>,
    last: i64,
}

#[derive(Default)]
pub struct Readers {
    map: BTreeMap<i32, Entry>,
}

impl Readers {
    pub fn apply(
        &mut self,
        pid: i32,
        starttime: u64,
        at: i64,
        window: u32,
        kind: Kind,
    ) -> Vec<Change> {
        let mut out = Vec::new();
        if self
            .map
            .get(&pid)
            .is_some_and(|entry| entry.starttime != starttime)
        {
            out.extend(self.remove(pid));
        }
        if kind == Kind::Exit {
            out.extend(self.remove(pid));
            return out;
        }
        let entry = self.map.entry(pid).or_insert_with(|| Entry {
            starttime,
            windows: BTreeMap::new(),
            attached: None,
            last: at,
        });
        entry.last = at;
        match kind {
            Kind::Close => {
                entry.windows.remove(&window);
            }
            Kind::Open => {
                entry.windows.entry(window).or_insert_with(|| Window {
                    since: at,
                    ..Window::default()
                });
            }
            Kind::Focus => {
                for (id, shown) in entry.windows.iter_mut() {
                    shown.focused = *id == window;
                }
                entry.windows.entry(window).or_insert_with(|| Window {
                    focused: true,
                    since: at,
                    ..Window::default()
                });
            }
            Kind::Blur => {
                if let Some(shown) = entry.windows.get_mut(&window) {
                    shown.focused = false;
                }
            }
            Kind::Show(page) => {
                let session = session_for(&page.agent, &page.session);
                let shown = entry.windows.entry(window).or_insert_with(|| Window {
                    since: at,
                    ..Window::default()
                });
                if shown.page != page.page || shown.session != session {
                    shown.since = at;
                }
                shown.page = page.page;
                shown.title = page.title;
                shown.session = session;
            }
            Kind::Exit => {}
        }
        out.extend(Self::follow(pid, entry));
        out
    }

    fn follow(pid: i32, entry: &mut Entry) -> Option<Change> {
        let focused = entry
            .windows
            .iter()
            .find(|(_, shown)| shown.focused)
            .and_then(|(id, shown)| Some((*id, shown, shown.session.as_ref()?)));
        let wanted = focused.map(|(id, shown, session)| Attached {
            window: id,
            page: shown.page.clone(),
            session: session.id.clone(),
        });
        if entry.attached == wanted {
            return None;
        }
        entry.attached = wanted;
        let Some((window, shown, session)) = focused else {
            return Some(Change::Detach { pid });
        };
        Some(Change::Attach {
            pid,
            starttime: entry.starttime,
            window,
            resource: shown.page.clone(),
            title: shown.title.clone(),
            agent: Some(session.agent.clone()).filter(|agent| !agent.is_empty()),
            session: Some(session.id.clone()),
        })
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
            Some(entry) if entry.attached.is_some() => vec![Change::Detach { pid }],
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
    pub window: u32,
    pub name: String,
    pub resource: String,
    pub title: String,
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
            .flat_map(|(pid, entry)| {
                let name = found
                    .iter()
                    .find(|f| f.pid == *pid)
                    .map_or(UNNAMED, |f| &f.name);
                entry.windows.iter().map(move |(window, shown)| Row {
                    pid: *pid,
                    window: *window,
                    name: name.into(),
                    resource: shown.page.clone(),
                    title: shown.title.clone(),
                    session: shown.session.as_ref().map(|session| session.id.clone()),
                    since: shown.since,
                    focused: shown.focused,
                })
            })
            .collect();
        rows.extend(
            found
                .iter()
                .filter(|f| {
                    known
                        .map
                        .get(&f.pid)
                        .is_none_or(|entry| entry.windows.is_empty())
                })
                .map(|f| Row {
                    pid: f.pid,
                    window: 0,
                    name: f.name.clone(),
                    resource: String::new(),
                    title: String::new(),
                    session: None,
                    since: f.since,
                    focused: focused == Some(f.pid),
                }),
        );
        Self { rows }
    }
}

fn reader_json(row: &Row) -> Value {
    json!({
        "pid": row.pid,
        "window": row.window,
        "name": row.name,
        "resource": row.resource,
        "title": row.title,
        "since": row.since,
        "focused": row.focused,
    })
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
                let Some(key) = process::key_for_pid(report.pid) else { continue };
                if report.kind != Kind::Exit
                    && !watched.contains(&key)
                    && let Some(watch) = process::open_watch(key)
                {
                    watched.insert(key);
                    tokio::spawn(watch_death(key, watch, deaths_tx.clone()));
                }
                known.apply(report.pid, key.starttime, report.at, report.window, report.kind)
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
                focused = match found.is_empty() {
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
