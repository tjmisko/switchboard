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
    pub status_since: i64,
    pub harness: crate::harness::Harness,
    pub cwd: Option<std::path::PathBuf>,
    pub children: usize,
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
        Self {
            version,
            generated_at: at,
            omitted: board
                .agents()
                .filter(|a| a.ended_at.is_none())
                .count()
                .saturating_sub(256),
            targets: board
                .agents()
                .filter(|a| a.ended_at.is_none())
                .take(256)
                .map(|a| Target {
                    key: a.process.process_key(),
                    tty: a.process.tty,
                    title: a.title.chars().take(256).collect(),
                    project: a.project.chars().take(256).collect(),
                    session: a.session.clone(),
                    observed_at: a.observed_at,
                    status: a.spans.status(),
                    status_since: a
                        .spans
                        .hot
                        .last()
                        .or_else(|| a.spans.settled.last())
                        .map_or(a.observed_at, |s| s.start),
                    harness: a.process.harness,
                    cwd: a.process.cwd.clone(),
                    children: a.spans.children.len(),
                })
                .collect(),
        }
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({"v": 1, "version": self.version, "generated_at": self.generated_at, "omitted": self.omitted,
            "targets": self.targets.iter().map(|t| serde_json::json!({
                "pid": t.key.pid, "starttime": t.key.starttime, "tty": t.tty,
                "boot": format!("{:032x}", t.key.boot),
                "title": t.title, "project": t.project, "session": t.session,
                "observed_at": t.observed_at,
                "status": t.status,
                "status_since": t.status_since,
                "agent": t.harness.process_name(), "children": t.children,
                "cwd": t.cwd,
            })).collect::<Vec<_>>()})
    }
}
