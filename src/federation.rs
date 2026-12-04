//! Hosts file and identity of board sessions from other hosts.

use crate::{
    model::agents::AgentKey, model::events::Place, model::live::Target, model::live::hidden,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

pub const SILENT_MS: i64 = 35_000;
pub const DROP_MS: i64 = 5 * 60_000;
pub const PENDING_MS: i64 = 30_000;
const MAX_PENDING: usize = 16;
const MAX_ROWS: usize = 256;
const MAX_TEXT: usize = 256;
const MAX_SUBAGENTS: usize = 128;

pub type PaneId = (i64, u64, u64);

pub fn valid_host(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.len() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

pub fn parse_hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for line in text.lines() {
        let name = line.split('#').next().unwrap_or_default().trim();
        if valid_host(name) && !hosts.iter().any(|h| h == name) {
            hosts.push(name.to_owned());
        }
    }
    hosts
}

pub fn load_hosts() -> std::io::Result<Vec<String>> {
    match std::fs::read_to_string(crate::config::hosts_path()) {
        Ok(text) => Ok(parse_hosts(&text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    Line(Vec<u8>),
    TooLong,
    Eof,
}

pub async fn read_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> std::io::Result<Read> {
    let mut line = Vec::new();
    let mut overflow = false;
    loop {
        let buffer = reader.fill_buf().await?;
        if buffer.is_empty() {
            return Ok(Read::Eof);
        }
        let end = buffer.iter().position(|b| *b == b'\n');
        let part = &buffer[..end.unwrap_or(buffer.len())];
        if !overflow && line.len() + part.len() <= max {
            line.extend_from_slice(part);
        } else {
            overflow = true;
            line = Vec::new();
        }
        let used = end.map_or(buffer.len(), |i| i + 1);
        reader.consume(used);
        if end.is_some() {
            return Ok(if overflow {
                Read::TooLong
            } else {
                Read::Line(line)
            });
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RemoteKey {
    pub host: String,
    pub boot: String,
    pub pid: i64,
    pub starttime: u64,
}

impl RemoteKey {
    pub fn tail(&self) -> String {
        format!(
            "boot:{}:pid:{}:start:{}",
            self.boot, self.pid, self.starttime
        )
    }

    pub fn selector(&self) -> String {
        format!("host:{}:{}", self.host, self.tail())
    }

    pub fn from_tail(host: &str, tail: &str) -> Option<Self> {
        let words: Vec<&str> = tail.split(':').collect();
        let [b, boot, p, pid, s, start] = words.as_slice() else {
            return None;
        };
        if (*b, *p, *s) != ("boot", "pid", "start") || !valid_boot(boot) || !valid_host(host) {
            return None;
        }
        Some(Self {
            host: host.to_owned(),
            boot: (*boot).to_owned(),
            pid: pid.parse().ok().filter(|pid| *pid > 0)?,
            starttime: start.parse().ok()?,
        })
    }

    pub fn from_selector(text: &str) -> Option<Self> {
        let (host, tail) = text.strip_prefix("host:")?.split_once(':')?;
        Self::from_tail(host, tail)
    }
}

fn valid_boot(boot: &str) -> bool {
    boot.len() == 32 && boot.chars().all(|c| c.is_ascii_hexdigit())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowId {
    Local(AgentKey),
    Remote(RemoteKey),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub boot: String,
    pub pid: i64,
    pub starttime: u64,
    pub status: u8,
    pub fields: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub publisher: (i64, u64, String),
    pub version: u64,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Snapshot {
        hostname: Option<String>,
        snapshot: Snapshot,
        forced: bool,
    },
    Heartbeat {
        hostname: Option<String>,
        forced: bool,
    },
}

fn text(value: &Value) -> Value {
    match value.as_str() {
        Some(s) => s
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_TEXT)
            .collect::<String>()
            .into(),
        None => Value::Null,
    }
}

fn subagents(value: &Value) -> Value {
    let list = value.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter()
        .take(MAX_SUBAGENTS)
        .filter_map(|s| {
            Some(json!({"id": text(&s["id"]).as_str()?.to_owned(), "type": text(&s["type"]), "open": s["open"] == true}))
        })
        .collect::<Vec<_>>()
        .into()
}

fn parent(value: &Value) -> Option<Value> {
    let pid = value["pid"].as_i64().filter(|pid| *pid > 0)?;
    let boot = value["boot"].as_str().filter(|b| valid_boot(b))?;
    Some(
        json!({"pid": pid, "starttime": value["starttime"].as_u64()?, "boot": boot.to_lowercase()}),
    )
}

fn parse_row(row: &Value) -> Option<Row> {
    if row.get("remote").is_some() || row.get("host").is_some() {
        return None;
    }
    let boot = row["boot"]
        .as_str()
        .filter(|b| valid_boot(b))?
        .to_lowercase();
    let status = row["status"].as_u64().filter(|s| *s <= 6).unwrap_or(0) as u8;
    let fields = json!({
        "title": text(&row["title"]), "project": text(&row["project"]),
        "session": text(&row["session"]), "agent": text(&row["agent"]),
        "harness": if row["harness"].is_string() { text(&row["harness"]) } else { text(&row["agent"]) }, "provider": text(&row["provider"]),
        "model": text(&row["model"]), "subagents": subagents(&row["subagents"]),
        "cwd": text(&row["cwd"]), "parent": parent(&row["parent"]),
        "observed_at": row["observed_at"].as_i64().unwrap_or(0),
        "status_since": row["status_since"].as_i64().unwrap_or(0),
        "children": row["children"].as_u64().unwrap_or(0).min(10_000),
        "suspended": row["suspended"] == true,
        "reattach": row["reattach"] == true,
    });
    Some(Row {
        boot,
        pid: row["pid"].as_i64().filter(|pid| *pid > 0)?,
        starttime: row["starttime"].as_u64()?,
        status,
        fields,
    })
}

pub fn parse_line(bytes: &[u8]) -> Result<Line, String> {
    let value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if value["v"] != 2 {
        return Err("unsupported contract version".into());
    }
    let hostname = value["hostname"]
        .as_str()
        .filter(|h| {
            !h.is_empty()
                && h.len() <= 255
                && h.chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
        .map(str::to_owned);
    let forced = value["forced"] == true;
    if value["heartbeat"] == true {
        return Ok(Line::Heartbeat { hostname, forced });
    }
    let missing = || "snapshot lacks publisher identity".to_string();
    let publisher = (
        value["publisher_pid"].as_i64().ok_or_else(missing)?,
        value["publisher_started"].as_u64().ok_or_else(missing)?,
        value["publisher_boot"]
            .as_str()
            .ok_or_else(missing)?
            .to_owned(),
    );
    let rows = value["targets"]
        .as_array()
        .ok_or("snapshot lacks targets")?;
    Ok(Line::Snapshot {
        hostname,
        forced,
        snapshot: Snapshot {
            publisher,
            version: value["version"].as_u64().ok_or("snapshot lacks version")?,
            rows: rows.iter().filter_map(parse_row).take(MAX_ROWS).collect(),
        },
    })
}

#[derive(Default)]
struct HostState {
    snapshot: Option<Snapshot>,
    hostname: Option<String>,
    last_seen: i64,
    connected: bool,
    reason: Option<String>,
    since: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostStatus {
    pub name: String,
    pub up: bool,
    pub reason: Option<String>,
    pub since: i64,
}

impl HostStatus {
    pub fn json(&self) -> Value {
        json!({"name": self.name, "up": self.up, "reason": self.reason, "since": self.since})
    }
}

pub fn transition_log(before: &HostStatus, after: &HostStatus) -> Option<String> {
    if after.up {
        before.reason.as_ref()?;
        return Some(format!("switchboard: federation host {} up", after.name));
    }
    let reason = after.reason.as_ref()?;
    if before.reason.as_ref() == Some(reason) {
        return None;
    }
    Some(format!(
        "switchboard: federation host {} down: {reason}",
        after.name
    ))
}

#[derive(Default)]
pub struct Hosts {
    hosts: BTreeMap<String, HostState>,
}

impl Hosts {
    pub fn new(names: &[String]) -> Self {
        Self {
            hosts: names
                .iter()
                .map(|n| (n.clone(), HostState::default()))
                .collect(),
        }
    }

    pub fn apply(&mut self, host: &str, line: Line, now: i64) -> bool {
        let Some(state) = self.hosts.get_mut(host) else {
            return false;
        };
        if !state.connected {
            state.since = now;
        }
        state.connected = true;
        state.reason = None;
        state.last_seen = now;
        let (name, snapshot) = match line {
            Line::Snapshot {
                hostname, snapshot, ..
            } => (hostname, Some(snapshot)),
            Line::Heartbeat { hostname, .. } => (hostname, None),
        };
        if name.is_some() {
            state.hostname = name;
        }
        let Some(snapshot) = snapshot else {
            return false;
        };
        let newer = match &state.snapshot {
            None => true,
            Some(old) if old.publisher == snapshot.publisher => snapshot.version > old.version,
            Some(old) if old.publisher.2 == snapshot.publisher.2 => {
                snapshot.publisher.1 > old.publisher.1
            }
            Some(_) => true,
        };
        if newer {
            state.snapshot = Some(snapshot);
        }
        newer
    }

    pub fn disconnected(&mut self, host: &str, reason: &str, now: i64) {
        let Some(state) = self.hosts.get_mut(host) else {
            return;
        };
        if state.connected || state.reason.as_deref() != Some(reason) {
            state.since = now;
        }
        state.connected = false;
        state.reason = Some(reason.to_owned());
    }

    pub fn statuses(&self) -> Vec<HostStatus> {
        self.hosts
            .iter()
            .map(|(name, state)| HostStatus {
                name: name.clone(),
                up: state.connected,
                reason: state.reason.clone(),
                since: state.since,
            })
            .collect()
    }

    pub fn expire(&mut self, now: i64) {
        for state in self.hosts.values_mut() {
            if state.snapshot.is_some() && now - state.last_seen > DROP_MS {
                state.snapshot = None;
            }
        }
    }

    pub fn stale(&self, host: &str, now: i64) -> bool {
        self.hosts
            .get(host)
            .is_none_or(|s| !s.connected || now - s.last_seen > SILENT_MS)
    }

    pub fn host_for(&self, hostname: &str) -> Option<&str> {
        self.hosts
            .iter()
            .find(|(_, s)| s.hostname.as_deref() == Some(hostname))
            .map(|(name, _)| name.as_str())
    }

    pub fn alias(&self, name: &str) -> Option<&str> {
        self.hosts
            .get_key_value(name)
            .map(|(name, _)| name.as_str())
    }

    pub fn rows(&self) -> impl Iterator<Item = (RemoteKey, &Row)> {
        self.hosts.iter().flat_map(|(host, state)| {
            state.snapshot.iter().flat_map(move |snapshot| {
                snapshot.rows.iter().map(move |row| {
                    let key = RemoteKey {
                        host: host.clone(),
                        boot: row.boot.clone(),
                        pid: row.pid,
                        starttime: row.starttime,
                    };
                    (key, row)
                })
            })
        })
    }

    pub fn lifetime(&self, host: &str, boot: &str, pid: i64) -> Option<u64> {
        self.rows()
            .find(|(k, _)| k.host == host && k.boot == boot && k.pid == pid)
            .map(|(k, _)| k.starttime)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum BindError {
    Malformed,
    UnknownHost,
    UnknownSession,
    StaleStart,
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed session value",
            Self::UnknownHost => "unknown host",
            Self::UnknownSession => "unknown remote session",
            Self::StaleStart => "stale remote session",
        })
    }
}

#[derive(Default)]
pub struct Bindings {
    pub bound: HashMap<RemoteKey, PaneId>,
    pending: Vec<(String, PaneId, i64)>,
}

impl Bindings {
    pub fn bind(
        &mut self,
        hosts: &Hosts,
        value: &str,
        pane: PaneId,
        now: i64,
    ) -> Result<RemoteKey, BindError> {
        let result = self.try_bind(hosts, value, pane);
        if result == Err(BindError::UnknownSession) && self.pending.len() < MAX_PENDING {
            self.pending.push((value.to_owned(), pane, now));
        }
        result
    }

    fn try_bind(
        &mut self,
        hosts: &Hosts,
        value: &str,
        pane: PaneId,
    ) -> Result<RemoteKey, BindError> {
        let (hostname, tail) = value.split_once(':').ok_or(BindError::Malformed)?;
        let host = hosts
            .host_for(hostname)
            .or_else(|| hosts.alias(hostname))
            .ok_or(BindError::UnknownHost)?;
        let key = RemoteKey::from_tail(host, tail).ok_or(BindError::Malformed)?;
        match hosts.lifetime(host, &key.boot, key.pid) {
            None => return Err(BindError::UnknownSession),
            Some(start) if start != key.starttime => return Err(BindError::StaleStart),
            Some(_) => {}
        }
        self.bound.retain(|_, bound| *bound != pane);
        self.bound.insert(key.clone(), pane);
        Ok(key)
    }

    pub fn retry(&mut self, hosts: &Hosts, now: i64) {
        let waiting = std::mem::take(&mut self.pending);
        for (value, pane, at) in waiting {
            if now - at > PENDING_MS {
                continue;
            }
            if self.try_bind(hosts, &value, pane) == Err(BindError::UnknownSession) {
                self.pending.push((value, pane, at));
            }
        }
    }

    pub fn prune(&mut self, hosts: &Hosts) {
        let live: std::collections::HashSet<RemoteKey> = hosts.rows().map(|(k, _)| k).collect();
        self.bound.retain(|key, _| live.contains(key));
    }
}

pub fn parse_pane_bind(command: &str) -> Option<(String, PaneId)> {
    let mut words = command.strip_prefix("pane-bind ")?.split(' ');
    let value = words.next()?.to_owned();
    let pane = (
        words.next()?.parse().ok()?,
        words.next()?.parse().ok()?,
        words.next()?.parse().ok()?,
    );
    words.next().is_none().then_some((value, pane))
}

#[derive(Clone, Debug, PartialEq)]
pub struct RemoteRow {
    pub key: RemoteKey,
    pub status: u8,
    pub suspended: bool,
    pub stale: bool,
    pub pane: Option<PaneId>,
    pub place: Option<Place>,
    pub observed_at: i64,
    pub json: Value,
}

#[derive(Debug, Default, PartialEq)]
pub struct RemoteView {
    pub revision: u64,
    pub rows: Vec<RemoteRow>,
    pub hosts: Vec<HostStatus>,
}

pub fn render(
    hosts: &Hosts,
    bindings: &Bindings,
    panes: &HashMap<PaneId, Option<Place>>,
    now: i64,
) -> Vec<RemoteRow> {
    hosts
        .rows()
        .map(|(key, row)| {
            let pane = bindings.bound.get(&key).copied();
            let place = pane.and_then(|p| panes.get(&p).copied().flatten());
            let navigable = pane.is_some_and(|p| panes.contains_key(&p));
            let stale = hosts.stale(&key.host, now);
            let mut json = row.fields.clone();
            json["host"] = key.host.clone().into();
            json["remote"] = true.into();
            json["pid"] = key.pid.into();
            json["starttime"] = key.starttime.into();
            json["boot"] = key.boot.clone().into();
            json["tty"] = 0.into();
            json["status"] = row.status.into();
            json["status_name"] = crate::model::status::Status::from_u8(row.status)
                .name()
                .into();
            json["workspace"] = place.map(|p| p.workspace).into();
            json["focused"] = false.into();
            json["stale"] = stale.into();
            json["navigable"] = navigable.into();
            json["selector"] = key.selector().into();
            RemoteRow {
                observed_at: row.fields["observed_at"].as_i64().unwrap_or(0),
                key,
                status: row.status,
                suspended: row.fields["suspended"] == true,
                stale,
                pane,
                place,
                json,
            }
        })
        .collect()
}

pub enum Merged<'a> {
    Local(usize, &'a Target),
    Remote(&'a RemoteRow),
}

type Order<'a> = (bool, Option<(bool, Place)>, u8, &'a str, i64, i64);

fn order<'a>(row: &Merged<'a>) -> Order<'a> {
    match row {
        Merged::Local(_, t) => {
            let place = t.place.map(|p| (hidden(&p), p));
            (
                place.is_none(),
                place,
                0,
                "",
                t.observed_at,
                t.key.parts().0.into(),
            )
        }
        Merged::Remote(r) => {
            let place = r.place.map(|p| (hidden(&p), p));
            let tier = u8::from(place.is_none());
            (
                place.is_none(),
                place,
                tier,
                &r.key.host,
                r.observed_at,
                r.key.pid,
            )
        }
    }
}

pub fn merge<'a>(local: &'a [Target], remote: &'a [RemoteRow]) -> Vec<Merged<'a>> {
    let mut rows: Vec<Merged<'a>> = local
        .iter()
        .enumerate()
        .map(|(i, t)| Merged::Local(i, t))
        .chain(remote.iter().map(Merged::Remote))
        .collect();
    rows.sort_by(|a, b| order(a).cmp(&order(b)));
    rows
}
