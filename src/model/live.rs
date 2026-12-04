//! Live view, republished after each change.

use crate::model::agents::AgentKey;
use crate::model::location::Location;
use crate::model::status::Status;
use crate::model::switchboard::Switchboard;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub key: AgentKey,
    pub location: Option<Location>,
    pub title: String,
    pub project: String,
    pub session: Option<String>,
    pub observed_at: i64,
    pub status: Status,
    pub suspended: bool,
    pub status_since: i64,
    pub harness: crate::harness::Harness,
    pub cwd: Option<std::path::PathBuf>,
    pub children: usize,
    pub children_seen: u64,
    pub place: Option<crate::model::events::Place>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub subagents: Vec<(String, String, bool)>,
    pub parent: Option<crate::process::ProcessKey>,
    pub waiting_on: Vec<crate::model::tasks::Held>,
    pub services: Vec<crate::model::tasks::Held>,
}

impl Target {
    pub fn navigable(&self) -> bool {
        self.location.is_some()
    }
}

#[derive(Debug, Default)]
pub struct LiveView {
    pub version: u64,
    pub generated_at: i64,
    pub targets: Vec<Target>,
    pub omitted: usize,
}

impl LiveView {
    pub fn new(board: &Switchboard, version: u64, at: i64) -> Self {
        let mut targets: Vec<Target> = board
            .agents()
            .filter(|a| a.ended_at.is_none())
            .map(|a| Target {
                key: a.key(),
                location: a.location,
                title: a.title.chars().take(256).collect(),
                project: a.project.chars().take(256).collect(),
                session: a.session.clone(),
                observed_at: a.observed_at,
                status: a.spans.status_underlying(),
                suspended: a.spans.is_suspended(),
                status_since: a
                    .spans
                    .hot
                    .last()
                    .or_else(|| a.spans.settled.last())
                    .map_or(a.observed_at, |s| s.start),
                harness: a.harness,
                cwd: a.cwd.clone(),
                children: a.spans.live_children(),
                children_seen: a.spans.children_seen(),
                place: a.location.and_then(|l| board.place(l)),
                provider: a.provider.clone(),
                model: a.model.clone(),
                subagents: a.spans.subagents(),
                parent: a.process().and_then(|p| p.parent),
                waiting_on: a.spans.waiting_on(),
                services: a.spans.services(),
            })
            .collect();
        targets.sort_by_key(order);
        let omitted = targets.len().saturating_sub(256);
        targets.truncate(256);
        Self {
            version,
            generated_at: at,
            targets,
            omitted,
        }
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({"v": 2, "version": self.version, "generated_at": self.generated_at, "omitted": self.omitted,
            "targets": self.targets.iter().map(Target::json).collect::<Vec<_>>()})
    }
}

impl Target {
    fn json(&self) -> serde_json::Value {
        let mut row = serde_json::json!({
            "tty": self.location.and_then(Location::tty).unwrap_or(0),
            "title": self.title, "project": self.project, "session": self.session,
            "observed_at": self.observed_at,
            "status": self.status as u8,
            "status_name": self.status.name(),
            "suspended": self.suspended,
            "status_since": self.status_since,
            "agent": self.harness.name(), "harness": self.harness.name(),
            "provider": self.provider, "model": self.model,
            "subagents": self.subagents.iter()
                .map(|(id, kind, open)| serde_json::json!({"id": id, "type": kind, "open": open}))
                .collect::<Vec<_>>(),
            "navigable": self.navigable(), "children": self.children, "children_seen": self.children_seen,
            "parent": self.parent.map(|p| serde_json::json!({"pid": p.pid, "starttime": p.starttime, "boot": format!("{:032x}", p.boot)})),
            "cwd": self.cwd,
            "workspace": self.place.map(|p| p.workspace),
            "waiting_on": self.waiting_on.iter().map(held).collect::<Vec<_>>(),
            "services": self.services.iter().map(held).collect::<Vec<_>>(),
        });
        match self.key {
            AgentKey::Process(key) => {
                row["pid"] = key.pid.into();
                row["starttime"] = key.starttime.into();
                row["boot"] = format!("{:032x}", key.boot).into();
                row["selector"] = format!(
                    "boot:{:032x}:pid:{}:start:{}",
                    key.boot, key.pid, key.starttime
                )
                .into();
            }
            AgentKey::Reported { serial } => {
                row["serial"] = serial.into();
            }
        }
        row
    }
}

fn held(held: &crate::model::tasks::Held) -> serde_json::Value {
    let mut row = serde_json::json!({"kind": held.kind, "since": held.since});
    if let Some(command) = &held.command {
        row["command"] = command.clone().into();
    }
    if let Some(service) = &held.service {
        row["name"] = service.name.clone().into();
        row["port"] = service.port.into();
        row["state"] = service.state.name().into();
        row["source"] = service.source.clone().into();
    }
    row
}

type Order = (bool, Option<(bool, crate::model::events::Place)>, i64, i32);

pub fn hidden(place: &crate::model::events::Place) -> bool {
    place.workspace < 0
}

fn order(t: &Target) -> Order {
    let place = t.place.map(|p| (hidden(&p), p));
    (place.is_none(), place, t.observed_at, t.key.parts().0)
}
