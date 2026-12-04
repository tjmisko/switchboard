//! Scans Claude artifacts and Codex rollouts for children, workflows, usage and limits.

use crate::{
    backfill::{self, BackfillRequest},
    claude::scan::{Run, Segmented},
    codex::rollout::Rollouts,
    model::events::Event,
    harness::Harness,
    model::live::LiveView,
    model::agents::AgentKey,
    model::status::Status,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::{Notify, mpsc, watch};

pub use crate::claude::scan::run_activity;

#[derive(Default)]
pub struct Scanner {
    pub(crate) cursors: HashMap<(AgentKey, PathBuf), u64>,
    pub(crate) sessions: HashMap<AgentKey, String>,
    pub(crate) markers: Option<PathBuf>,
    pub(crate) backfills: Vec<BackfillRequest>,
    pub(crate) titles: HashMap<AgentKey, String>,
    pub(crate) runs: HashMap<(AgentKey, String), Run>,
    pub(crate) workers: HashMap<(AgentKey, String, String), (i64, i64, bool)>,
    pub(crate) dead: HashMap<(AgentKey, String), (Option<SystemTime>, Option<SystemTime>)>,
    pub(crate) links: HashMap<AgentKey, (String, i64)>,
    pub(crate) codex: Rollouts,
    pub(crate) segmented: HashMap<(AgentKey, PathBuf), Segmented>,
    pub(crate) task_calls: HashMap<AgentKey, HashMap<String, String>>,
}

pub async fn run(
    mut views: watch::Receiver<Arc<LiveView>>,
    tx: mpsc::Sender<Event>,
    rescan: Arc<Notify>,
    backfills: mpsc::UnboundedSender<BackfillRequest>,
) {
    let base = std::env::var_os("SWITCHBOARD_CLAUDE_PROJECTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude/projects")
        });
    let sessions = std::env::var_os("SWITCHBOARD_CLAUDE_SESSIONS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude/sessions")
        });
    let codex = std::env::var_os("SWITCHBOARD_CODEX_INDEX")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".codex/session_index.jsonl")
        });
    let rollouts = codex
        .parent()
        .map(|parent| parent.join("sessions"))
        .unwrap_or_default();
    let mut scanner = Scanner::default().with_markers(backfill::marker_dir());
    let mut full = true;
    let mut quiet_ticks = 0;
    loop {
        let roots = views.borrow_and_update().targets.clone();
        let scan_transcripts = full
            || roots
                .iter()
                .any(|r| r.harness == Harness::Claude && r.status == Status::Permission);
        crate::counters::add(&crate::counters::SCAN_LOOPS, 1);
        if scan_transcripts {
            crate::counters::add(&crate::counters::SCAN_FULL, 1);
        }
        let scan_start = std::time::Instant::now();
        let path = base.clone();
        let sessions = sessions.clone();
        let codex = codex.clone();
        let rollouts = rollouts.clone();
        let result = tokio::task::spawn_blocking(move || {
            let at = chrono::Utc::now().timestamp_millis();
            let mut events = scanner.workflows(&path, &roots, at);
            if scan_transcripts {
                events.extend(scanner.links(&sessions, &roots, at));
                events.extend(scanner.scan(&path, &roots, at));
                events.extend(scanner.names(&sessions, &roots, at));
                events.extend(scanner.rollouts(&codex, &rollouts, &roots, at));
            }
            (scanner, events)
        })
        .await;
        let Ok((next, events)) = result else {
            return;
        };
        scanner = next;
        crate::counters::since(&crate::counters::SCAN_US, scan_start);
        for request in scanner.take_backfills() {
            let _ = backfills.send(request);
        }
        for event in events {
            if tx.send(event).await.is_err() {
                return;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(5)) => {
                crate::counters::add(&crate::counters::SCAN_WAKE_TIMER, 1);
                quiet_ticks += 1;
                full = quiet_ticks >= 4;
            },
            _ = rescan.notified() => {
                crate::counters::add(&crate::counters::SCAN_WAKE_RESCAN, 1);
                full = true;
            }
            changed = views.changed() => {
                if changed.is_err() {
                    return;
                }
                crate::counters::add(&crate::counters::SCAN_WAKE_VIEW, 1);
                full = true;
            },
        }
        if full {
            quiet_ticks = 0;
        }
    }
}
