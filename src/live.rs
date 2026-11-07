use crate::process::ProcessKey;
use crate::switchboard::Switchboard;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub key: ProcessKey,
    pub tty: i32,
    pub title: String,
    pub project: String,
    pub session: Option<String>,
    pub observed_at: i64,
    pub status: u8,
    pub suspended: bool,
    pub status_since: i64,
    pub harness: crate::harness::Harness,
    pub cwd: Option<std::path::PathBuf>,
    pub children: usize,
    pub children_seen: u64,
    pub place: Option<crate::events::Place>,
}

impl Target {
    pub fn navigable(&self) -> bool {
        !matches!(self.harness, crate::harness::Harness::External(_))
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
                key: a.process.process_key(),
                tty: a.process.tty,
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
                harness: a.process.harness,
                cwd: a.process.cwd.clone(),
                children: a.spans.live_children(),
                children_seen: a.spans.children_seen(),
                place: board.place(a.process.tty),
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
            "targets": self.targets.iter().map(|t| serde_json::json!({
                "pid": t.key.pid, "starttime": t.key.starttime, "tty": t.tty,
                "boot": format!("{:032x}", t.key.boot),
                "title": t.title, "project": t.project, "session": t.session,
                "observed_at": t.observed_at,
                "status": t.status,
                "status_name": status_name(t.status),
                "suspended": t.suspended,
                "status_since": t.status_since,
                "agent": t.harness.name(), "navigable": t.navigable(), "children": t.children, "children_seen": t.children_seen,
                "cwd": t.cwd,
                "workspace": t.place.map(|p| p.workspace),
            })).collect::<Vec<_>>()})
    }
}

pub fn status_name(status: u8) -> &'static str {
    match status {
        1 => "working",
        2 => "idle",
        3 => "permission",
        4 => "delegating",
        5 => "suspended",
        6 => "limited",
        _ => "unknown",
    }
}

type Order = (bool, Option<(bool, crate::events::Place)>, i64, i32);

fn order(t: &Target) -> Order {
    let place = t.place.map(|p| (p.workspace < 0, p));
    (place.is_none(), place, t.observed_at, t.key.pid)
}
