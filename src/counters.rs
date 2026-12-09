//! Process-wide counters, printed by `switchboard metrics`.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub static PROC_WALKS: AtomicU64 = AtomicU64::new(0);
pub static PROC_WALK_PIDS: AtomicU64 = AtomicU64::new(0);
pub static PROC_WALK_US: AtomicU64 = AtomicU64::new(0);
pub static CMDLINE_READS: AtomicU64 = AtomicU64::new(0);
pub static POLL_TICKS: AtomicU64 = AtomicU64::new(0);
pub static POLL_HINTS: AtomicU64 = AtomicU64::new(0);
pub static DEAD_CHECKS: AtomicU64 = AtomicU64::new(0);
pub static DEAD_FOUND: AtomicU64 = AtomicU64::new(0);
pub static PIDFD_DEATHS: AtomicU64 = AtomicU64::new(0);
pub static SPAWNS_WEZTERM: AtomicU64 = AtomicU64::new(0);
pub static WEZTERM_PUSHED: AtomicU64 = AtomicU64::new(0);
pub static SPAWNS_OTHER: AtomicU64 = AtomicU64::new(0);
pub static SPAWN_US: AtomicU64 = AtomicU64::new(0);
pub static SCAN_LOOPS: AtomicU64 = AtomicU64::new(0);
pub static SCAN_FULL: AtomicU64 = AtomicU64::new(0);
pub static SCAN_US: AtomicU64 = AtomicU64::new(0);
pub static SCAN_WAKE_TIMER: AtomicU64 = AtomicU64::new(0);
pub static SCAN_WAKE_RESCAN: AtomicU64 = AtomicU64::new(0);
pub static SCAN_WAKE_VIEW: AtomicU64 = AtomicU64::new(0);
pub static VIEW_PUBLISHES: AtomicU64 = AtomicU64::new(0);
pub static ROUTE_REFRESHES: AtomicU64 = AtomicU64::new(0);
pub static ROUTE_REFRESH_US: AtomicU64 = AtomicU64::new(0);

pub fn add(counter: &AtomicU64, n: u64) {
    counter.fetch_add(n, Relaxed);
}

pub fn since(counter: &AtomicU64, start: Instant) {
    counter.fetch_add(start.elapsed().as_micros() as u64, Relaxed);
}

pub fn json() -> serde_json::Value {
    let all: [(&str, &AtomicU64); 23] = [
        ("proc_walks", &PROC_WALKS),
        ("proc_walk_pids", &PROC_WALK_PIDS),
        ("proc_walk_us", &PROC_WALK_US),
        ("cmdline_reads", &CMDLINE_READS),
        ("poll_ticks", &POLL_TICKS),
        ("poll_hints", &POLL_HINTS),
        ("dead_checks", &DEAD_CHECKS),
        ("dead_found", &DEAD_FOUND),
        ("pidfd_deaths", &PIDFD_DEATHS),
        ("spawns_wezterm", &SPAWNS_WEZTERM),
        ("wezterm_pushed", &WEZTERM_PUSHED),
        ("spawns_other", &SPAWNS_OTHER),
        ("spawn_us", &SPAWN_US),
        ("scan_loops", &SCAN_LOOPS),
        ("scan_full", &SCAN_FULL),
        ("scan_us", &SCAN_US),
        ("scan_wake_timer", &SCAN_WAKE_TIMER),
        ("scan_wake_rescan", &SCAN_WAKE_RESCAN),
        ("scan_wake_view", &SCAN_WAKE_VIEW),
        ("view_publishes", &VIEW_PUBLISHES),
        ("route_refreshes", &ROUTE_REFRESHES),
        ("route_refresh_us", &ROUTE_REFRESH_US),
        ("uptime_s", &UPTIME_S),
    ];
    UPTIME_S.store(START.get_or_init(Instant::now).elapsed().as_secs(), Relaxed);
    all.iter()
        .map(|(k, v)| (k.to_string(), v.load(Relaxed).into()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

pub static FOCUS_WINDOW: Latency = Latency::new();
pub static FOCUS_PANE: Latency = Latency::new();

const LATENCY_KEPT: usize = 256;

pub struct Latency {
    changes: AtomicU64,
    last_at_ms: AtomicU64,
    recent: Mutex<VecDeque<u64>>,
}

impl Latency {
    pub const fn new() -> Latency {
        Latency {
            changes: AtomicU64::new(0),
            last_at_ms: AtomicU64::new(0),
            recent: Mutex::new(VecDeque::new()),
        }
    }

    pub fn arrived(&self, delay_us: Option<u64>) {
        self.changes.fetch_add(1, Relaxed);
        self.last_at_ms.store(unix_ms(SystemTime::now()), Relaxed);
        let Some(delay_us) = delay_us else {
            return;
        };
        let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        if recent.len() == LATENCY_KEPT {
            recent.pop_front();
        }
        recent.push_back(delay_us);
    }

    pub fn json(&self) -> serde_json::Value {
        let mut sorted: Vec<u64> = self
            .recent
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .copied()
            .collect();
        sorted.sort_unstable();
        serde_json::json!({
            "changes": self.changes.load(Relaxed),
            "last_at_ms": self.last_at_ms.load(Relaxed),
            "samples": sorted.len(),
            "p50_us": percentile(&sorted, 50),
            "p95_us": percentile(&sorted, 95),
            "max_us": sorted.last(),
        })
    }
}

impl Default for Latency {
    fn default() -> Latency {
        Latency::new()
    }
}

pub fn percentile(sorted: &[u64], p: usize) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (p * sorted.len()).div_ceil(100).clamp(1, sorted.len());
    Some(sorted[rank - 1])
}

pub fn unix_ms(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn us_since_unix_ms(earlier_ms: u64, now: SystemTime) -> Option<u64> {
    let now_ms = unix_ms(now);
    (earlier_ms <= now_ms).then(|| (now_ms - earlier_ms) * 1000)
}

pub fn user_focus_change<T: PartialEq>(old: &Option<T>, new: &Option<T>, dispatched: bool) -> bool {
    !dispatched && old.is_some() && new.is_some() && old != new
}

pub fn focus_latency_json() -> serde_json::Value {
    serde_json::json!({"window": FOCUS_WINDOW.json(), "pane": FOCUS_PANE.json()})
}

static UPTIME_S: AtomicU64 = AtomicU64::new(0);
pub static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
