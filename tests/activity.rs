use switchboard::{
    Switchboard,
    events::{Event, EventKind},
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
    let mut board = Switchboard::new();
    assert!(board.apply(edge(10, true)));
    assert!(!board.apply(edge(20, true)));
    assert!(board.apply(edge(30, false)));
    assert_eq!(board.activity(), &[(10, true), (30, false)]);
}

#[test]
fn should_ignore_an_edge_when_it_is_older_than_the_last() {
    let mut board = Switchboard::new();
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
    let dir = std::env::temp_dir().join(format!("switchboard-activity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = std::os::unix::net::UnixDatagram::bind(dir.join("hooks.sock")).unwrap();
    socket.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .args(["activity", "idle"])
        .env("SWITCHBOARD_RUNTIME_DIR", &dir)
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
        .env("SWITCHBOARD_RUNTIME_DIR", std::env::temp_dir())
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn should_fail_quietly_when_no_daemon_listens() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .args(["activity", "active"])
        .env("SWITCHBOARD_RUNTIME_DIR", format!("/tmp/switchboard-missing-{}", std::process::id()))
        .output()
        .unwrap();
    assert!(!output.status.success());
}

#[test]
fn should_store_edges_in_sqlite_when_an_old_log_is_imported() {
    let dir = std::env::temp_dir().join(format!("switchboard-activity-log-{}", std::process::id()));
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
