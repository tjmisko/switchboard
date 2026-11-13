#![cfg(feature = "history")]
mod common;

use switchboard::{
    model::events::{Event, EventKind},
    history::EdgeLog,
    view::{Window, activity_spans},
    wire,
};
use serde_json::json;

fn edge(at: i64, active: bool) -> Event {
    Event {
        at,
        kind: EventKind::Activity { active },
    }
}

trait EdgeTest {
    fn apply(&mut self, event: Event) -> bool;
    fn take_settled(&mut self) -> switchboard::settled::Settled;
    fn activity_around(&self, start: i64, end: i64) -> Vec<(i64, bool)>;
}

impl EdgeTest for EdgeLog {
    fn apply(&mut self, event: Event) -> bool {
        let EventKind::Activity { active } = event.kind else {
            panic!("not an activity edge")
        };
        self.push(event.at, switchboard::history::Edge::Activity(active))
    }

    fn take_settled(&mut self) -> switchboard::settled::Settled {
        let new = self.take_new();
        switchboard::settled::Settled { activity: new.activity, focus: new.focus, ..Default::default() }
    }

    fn activity_around(&self, start: i64, end: i64) -> Vec<(i64, bool)> {
        self.around(start, end).activity
    }
}

fn window(start: i64, end: i64) -> Window {
    Window {
        day: "test".into(),
        start,
        end,
    }
}

const HOUR: i64 = 3_600_000;

#[test]
fn should_survive_the_wire_when_an_activity_edge_is_encoded() {
    for active in [true, false] {
        let bytes = wire::encode(&edge(5, active)).unwrap();
        let EventKind::Activity { active: back } = wire::decode(&bytes).unwrap().kind else {
            panic!()
        };
        assert_eq!(back, active);
    }
}

#[test]
fn should_reject_the_record_when_the_activity_byte_is_invalid() {
    let mut bytes = wire::encode(&edge(5, true)).unwrap();
    *bytes.last_mut().unwrap() = 2;
    assert!(wire::decode(&bytes).is_err());
    bytes.pop();
    assert!(wire::decode(&bytes).is_err());
}

#[test]
fn should_record_only_changes_when_the_same_state_repeats() {
    let mut board = EdgeLog::new();
    assert!(board.apply(edge(10, true)));
    assert!(!board.apply(edge(20, true)));
    assert!(board.apply(edge(30, false)));
    assert_eq!(board.activity(), &[(10, true), (30, false)]);
}

#[test]
fn should_ignore_an_edge_when_it_is_older_than_the_last() {
    let mut board = EdgeLog::new();
    board.apply(edge(30, true));
    assert!(!board.apply(edge(10, false)));
    assert_eq!(board.activity(), &[(30, true)]);
}

#[test]
fn should_tile_from_the_first_edge_when_building_spans() {
    let edges = [(100, true), (200, false), (300, true)];
    let spans = activity_spans(&edges, &window(0, 1000), 1000);
    assert_eq!(spans, vec![json!([100, 100, 1]), json!([200, 100, 0]), json!([300, null, 1])]);
}

#[test]
fn should_leave_time_before_the_first_edge_unknown() {
    let spans = activity_spans(&[(500, false)], &window(0, 1000), 1000);
    assert_eq!(spans, vec![json!([500, null, 0])]);
}

#[test]
fn should_carry_the_state_into_the_window_when_the_edge_is_earlier() {
    let edges = [(10, true), (HOUR, false)];
    let spans = activity_spans(&edges, &window(1000, 2 * HOUR), 3 * HOUR);
    assert_eq!(spans[0], json!([0, HOUR - 1000, 1]));
    assert_eq!(spans[1], json!([HOUR - 1000, HOUR, 0]));
}

#[test]
fn should_skip_edges_when_they_fall_outside_the_window() {
    let edges = [(10, true), (20, false), (5000, true)];
    let spans = activity_spans(&edges, &window(100, 200), 9000);
    assert_eq!(spans, vec![json!([0, 100, 0])]);
}

#[test]
fn should_cap_an_active_hold_when_the_watcher_goes_silent() {
    let spans = activity_spans(&[(0, true)], &window(0, 10 * HOUR), 5 * HOUR);
    assert_eq!(spans, vec![json!([0, 2 * HOUR, 1])]);
}

#[test]
fn should_keep_an_active_hold_open_when_it_is_recent() {
    let spans = activity_spans(&[(0, true)], &window(0, 10 * HOUR), HOUR);
    assert_eq!(spans, vec![json!([0, null, 1])]);
}

#[test]
fn should_close_an_idle_span_at_the_window_end_when_the_day_is_over() {
    let spans = activity_spans(&[(100, false)], &window(0, 1000), 5000);
    assert_eq!(spans, vec![json!([100, 900, 0])]);
}

#[test]
fn should_return_nothing_when_no_edges_exist() {
    assert!(activity_spans(&[], &window(0, 1000), 1000).is_empty());
}

#[test]
fn should_send_a_datagram_when_the_cli_reports_activity() {
    let dir = common::scratch(format!("switchboard-activity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = std::os::unix::net::UnixDatagram::bind(dir.join("hooks.sock")).unwrap();
    socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .args(["activity", "idle"])
        .env("SWITCHBOARD_RUNTIME_DIR", &dir)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .status()
        .unwrap();
    assert!(status.success());
    let mut buffer = vec![0; wire::MAX_RECORD];
    let n = socket.recv(&mut buffer).unwrap();
    let EventKind::Activity { active } = wire::decode(&buffer[..n]).unwrap().kind else {
        panic!()
    };
    assert!(!active);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_fail_when_the_cli_gets_an_unknown_state() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .args(["activity", "asleep"])
        .env("SWITCHBOARD_RUNTIME_DIR", common::scratch_dir(format!("switchboard-env-home-{}", std::process::id())))
        .env("HOME", common::scratch_dir(format!("switchboard-env-home-{}", std::process::id())))
        .env("XDG_CONFIG_HOME", common::scratch_dir(format!("switchboard-env-home-{}", std::process::id())))
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn should_fail_quietly_when_no_daemon_listens() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .args(["activity", "active"])
        .env("SWITCHBOARD_RUNTIME_DIR", format!("/tmp/switchboard-missing-{}", std::process::id()))
        .env("HOME", common::scratch_dir(format!("switchboard-env-home-{}", std::process::id())))
        .env("XDG_CONFIG_HOME", common::scratch_dir(format!("switchboard-env-home-{}", std::process::id())))
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn should_store_edges_in_sqlite_when_an_old_log_is_imported() {
    let dir = common::scratch(format!("switchboard-activity-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut bytes = Vec::new();
    for event in [edge(10, true), edge(20, false)] {
        let record = wire::encode(&event).unwrap();
        bytes.extend((record.len() as u32).to_le_bytes());
        bytes.extend(record);
    }
    std::fs::write(dir.join("2026-11-01.sblog"), bytes).unwrap();
    let mut conn = switchboard::history::open(&dir.join("history.sqlite")).unwrap();
    switchboard::log::import(&mut conn, &dir, 30, &mut |_| true).unwrap();
    let stored = switchboard::history::read_stored(&conn, 0, 30).unwrap();
    assert_eq!(stored.activity, vec![(10, true), (20, false)]);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn temp_db(name: &str) -> std::path::PathBuf {
    let dir = common::scratch(format!("switchboard-activity-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("history.sqlite")
}

fn alternating(board: &mut EdgeLog, ats: impl IntoIterator<Item = i64>) {
    for at in ats {
        board.apply(edge(at, at % 20 == 0));
    }
}

#[test]
fn should_drop_flushed_activity_edges_from_memory_when_the_watermark_passes_them() {
    let mut board = EdgeLog::new();
    alternating(&mut board, [10, 20, 30]);
    board.trim_flushed(20, i64::MIN);
    assert_eq!(board.activity(), &[(20, true), (30, false)]);
}

#[test]
fn should_keep_the_last_activity_edge_when_every_edge_is_flushed() {
    let mut board = EdgeLog::new();
    alternating(&mut board, [10, 20, 30]);
    board.trim_flushed(1_000, i64::MIN);
    assert_eq!(board.activity(), &[(30, false)]);
    assert!(!board.apply(edge(40, false)));
}

fn open_history(path: std::path::PathBuf) -> switchboard::history::History {
    switchboard::history::History::open_at(&switchboard::config::Record::History, path).0
}

fn flush_pending(history: &mut switchboard::history::History) {
    history.record(switchboard::settled::Settled::default(), Vec::new());
}

fn kept_activity_edges(history: &switchboard::history::History) -> usize {
    history.edges_around(0, 100).activity.len()
}

#[test]
fn should_keep_unflushed_activity_edges_when_the_flush_fails() {
    let dir = temp_db("fails").parent().unwrap().to_path_buf();
    let blocker = dir.join("blocked");
    std::fs::write(&blocker, "").unwrap();
    let mut history = open_history(blocker.join("history.sqlite"));
    for at in [10, 20, 30] {
        history.edge(at, switchboard::history::Edge::Activity(at % 20 == 0));
    }
    std::thread::sleep(std::time::Duration::from_millis(1_500));
    flush_pending(&mut history);
    assert_eq!(kept_activity_edges(&history), 3);
}

#[test]
fn should_advance_the_activity_watermark_only_after_the_flush_commits() {
    let path = temp_db("watermark");
    let mut lock = switchboard::history::open(&path).unwrap();
    let held = lock
        .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
        .unwrap();
    let mut history = open_history(path.clone());
    history.edge(10, switchboard::history::Edge::Activity(false));
    history.edge(20, switchboard::history::Edge::Activity(true));
    std::thread::sleep(std::time::Duration::from_millis(1_500));
    flush_pending(&mut history);
    assert_eq!(kept_activity_edges(&history), 2);
    held.commit().unwrap();
    drop(lock);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while kept_activity_edges(&history) > 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
        flush_pending(&mut history);
    }
    assert_eq!(kept_activity_edges(&history), 1);
    let conn = switchboard::history::open(&path).unwrap();
    assert_eq!(switchboard::history::read_stored(&conn, 0, 100).unwrap().activity.len(), 2);
}

#[test]
fn should_build_the_same_timeline_when_part_of_the_activity_edges_is_flushed_and_trimmed() {
    let mut whole = EdgeLog::new();
    let mut split = EdgeLog::new();
    let mut conn = switchboard::history::open(&temp_db("straddle")).unwrap();
    for (i, at) in [10, 20, 30, 40, 50].into_iter().enumerate() {
        whole.apply(edge(at, at % 20 == 0));
        split.apply(edge(at, at % 20 == 0));
        if i == 2 {
            switchboard::history::write_settled(&mut conn, &split.take_settled()).unwrap();
        }
    }
    split.trim_flushed(30, i64::MIN);
    assert_eq!(split.activity().len(), 3);
    let empty = switchboard::history::open(&temp_db("empty")).unwrap();
    for (start, end) in [(0, 100), (25, 45), (60, 70)] {
        let build = |board: &EdgeLog, conn: &rusqlite::Connection| {
            let history = switchboard::view::History {
                version: 1,
                generated_at: 100,
                agents: Vec::new(),
                usage: Vec::new(),
                activity: board.activity_around(start, end),
                focus: Vec::new(),
            };
            let stored = switchboard::history::read_stored(conn, start, end).unwrap();
            switchboard::view::envelope_stored(history, &window(start, end), &stored)
        };
        assert_eq!(build(&split, &conn), build(&whole, &empty));
    }
}

#[test]
fn should_copy_no_activity_edges_except_the_bracketing_ones_when_the_window_is_a_past_day() {
    let mut board = EdgeLog::new();
    for i in 1..=100 {
        board.apply(edge(i * 10, i % 2 == 0));
    }
    let ats = |around: Vec<(i64, bool)>| around.iter().map(|e| e.0).collect::<Vec<_>>();
    assert_eq!(ats(board.activity_around(500, 520)), vec![490, 500, 510, 520]);
    assert_eq!(ats(board.activity_around(0, 5)), vec![10]);
    assert_eq!(ats(board.activity_around(2_000, 3_000)), vec![1_000]);
}

#[test]
fn should_evict_the_oldest_activity_edge_when_the_fallback_cap_is_reached() {
    let mut board = EdgeLog::new();
    for i in 1..=100_001 {
        board.apply(edge(i, i % 2 == 0));
    }
    assert_eq!(board.activity().len(), 100_000);
    assert_eq!(board.activity().front().map(|e| e.0), Some(2));
    assert_eq!(board.activity().back().map(|e| e.0), Some(100_001));
}

#[test]
fn should_keep_an_unflushed_activity_edge_when_it_shares_the_watermarks_millisecond() {
    let mut board = EdgeLog::new();
    board.apply(edge(100, true));
    board.apply(edge(100, false));
    board.apply(edge(100, true));
    board.trim_flushed(100, i64::MIN);
    assert_eq!(board.activity(), &[(100, true), (100, false), (100, true)]);
}
