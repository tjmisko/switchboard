//! Process-wide counters, printed by `switchboard metrics`.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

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

static UPTIME_S: AtomicU64 = AtomicU64::new(0);
pub static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
