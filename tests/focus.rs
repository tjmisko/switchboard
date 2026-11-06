use switchboard::{
    Harness, Process, Switchboard,
    events::{Action, Event, EventKind, Focus, Hook},
    federation::RemoteKey,
    history,
    process::ProcessKey,
    view::{History, Window, envelope_stored, envelope_with},
    wire,
};
use serde_json::json;
use std::path::PathBuf;

const T: i64 = 1_700_000_000_000;

fn process(pid: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 0,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: procfs::process::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    }
}

fn key(pid: i32) -> ProcessKey {
    process(pid).process_key()
}

fn remote(pid: i64) -> RemoteKey {
    RemoteKey {
        host: "h".into(),
        boot: "b".into(),
        pid,
        starttime: 7,
    }
}

fn edge(at: i64, target: Focus) -> Event {
    Event {
        at,
        kind: EventKind::Focus(target),
    }
}

fn detect(pid: i32, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::ProcessDetect(process(pid)),
    }
}

fn hook(pid: i32, session: &str, action: Action, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::Hook(Hook {
            key: Some(key(pid)),
            session: session.into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: true,
            label: None,
            tool: None,
            hint: false,
        }),
    }
}

fn window() -> Window {
    Window {
        day: "test".into(),
        start: T,
        end: T + 100_000,
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-focus-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("history.sqlite")
}

fn board_of(events: Vec<Event>) -> Switchboard {
    let mut board = Switchboard::new();
    for event in events {
        board.apply(event);
    }
    board
}

fn envelope(board: &Switchboard, focus: Vec<(i64, Focus)>, window: &Window, now: i64) -> serde_json::Value {
    let history = History {
        version: 1,
        generated_at: now,
        agents: board.agents().cloned().collect(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus,
    };
    envelope_with(history, window, &[])
}

fn closed_lane() -> Switchboard {
    board_of(vec![
        detect(42, 0),
        hook(42, "s1", Action::RunStart, 10_000),
        hook(42, "s1", Action::RunEnd, 30_000),
        Event { at: T + 30_000, kind: EventKind::ProcessDeath(key(42)) },
    ])
}

fn live_lane() -> Switchboard {
    board_of(vec![detect(42, 0), hook(42, "s1", Action::RunStart, 10_000)])
}

#[test]
fn should_record_one_edge_when_focus_moves_to_a_local_session() {
    let mut board = Switchboard::new();
    assert!(board.apply(edge(10, Focus::Local(key(1)))));
    assert_eq!(board.focus(), &[(10, Focus::Local(key(1)))]);
}

#[test]
fn should_ignore_an_edge_when_it_repeats_the_last_target() {
    let mut board = Switchboard::new();
    board.apply(edge(10, Focus::Local(key(1))));
    assert!(!board.apply(edge(20, Focus::Local(key(1)))));
    assert_eq!(board.focus().len(), 1);
}

#[test]
fn should_ignore_an_edge_when_it_is_older_than_the_last_edge() {
    let mut board = Switchboard::new();
    board.apply(edge(30, Focus::Local(key(1))));
    assert!(!board.apply(edge(10, Focus::Local(key(2)))));
    assert_eq!(board.focus(), &[(30, Focus::Local(key(1)))]);
}

#[test]
fn should_record_a_none_edge_when_focus_leaves_all_agents() {
    let mut board = Switchboard::new();
    board.apply(edge(10, Focus::Local(key(1))));
    assert!(board.apply(edge(20, Focus::None)));
    assert_eq!(board.focus().last(), Some(&(20, Focus::None)));
}

#[test]
fn should_accept_a_none_edge_when_the_board_has_no_edges_yet() {
    let mut board = Switchboard::new();
    assert!(board.apply(edge(10, Focus::None)));
    assert_eq!(board.focus(), &[(10, Focus::None)]);
}

#[test]
fn should_record_a_remote_edge_when_focus_moves_to_a_remote_session() {
    let mut board = Switchboard::new();
    assert!(board.apply(edge(10, Focus::Remote(remote(5)))));
    assert!(board.apply(edge(20, Focus::Remote(remote(6)))));
    assert_eq!(board.focus()[1], (20, Focus::Remote(remote(6))));
}

#[test]
fn should_move_new_edges_into_settled_exactly_once_when_settled_twice() {
    let mut board = Switchboard::new();
    board.apply(edge(10, Focus::Local(key(1))));
    assert_eq!(board.take_settled().focus, vec![(10, Focus::Local(key(1)))]);
    assert!(board.take_settled().focus.is_empty());
    assert_eq!(board.focus().len(), 1);
}

#[test]
fn should_reject_encoding_when_the_event_is_a_focus_edge() {
    assert!(wire::encode(&edge(10, Focus::None)).is_err());
}

#[test]
fn should_round_trip_local_remote_and_none_edges_when_settled_and_read_back() {
    let mut conn = history::open(&temp("round")).unwrap();
    let mut board = Switchboard::new();
    board.apply(edge(10, Focus::Local(key(1))));
    board.apply(edge(20, Focus::Remote(remote(5))));
    board.apply(edge(30, Focus::None));
    history::write_settled(&mut conn, &board.take_settled()).unwrap();
    let stored = history::read_stored(&conn, 0, 100).unwrap();
    assert_eq!(
        stored.focus,
        vec![
            (10, Focus::Local(key(1))),
            (20, Focus::Remote(remote(5))),
            (30, Focus::None)
        ]
    );
}

#[test]
fn should_include_the_last_edge_before_the_window_when_reading_a_window() {
    let mut conn = history::open(&temp("before")).unwrap();
    let mut board = Switchboard::new();
    board.apply(edge(10, Focus::Local(key(1))));
    board.apply(edge(20, Focus::Local(key(2))));
    board.apply(edge(60, Focus::None));
    board.apply(edge(90, Focus::Local(key(3))));
    history::write_settled(&mut conn, &board.take_settled()).unwrap();
    let stored = history::read_stored(&conn, 30, 70).unwrap();
    assert_eq!(
        stored.focus,
        vec![(20, Focus::Local(key(2))), (60, Focus::None), (90, Focus::Local(key(3)))]
    );
}

#[test]
fn should_not_duplicate_edges_when_the_same_settled_batch_is_written_twice() {
    let mut conn = history::open(&temp("twice")).unwrap();
    let mut board = Switchboard::new();
    board.apply(edge(10, Focus::Local(key(1))));
    board.apply(edge(20, Focus::None));
    let settled = board.take_settled();
    history::write_settled(&mut conn, &settled).unwrap();
    history::write_settled(&mut conn, &settled).unwrap();
    assert_eq!(history::read_stored(&conn, 0, 100).unwrap().focus.len(), 2);
}

#[test]
fn should_merge_stored_and_in_memory_edges_without_duplicates_when_building_the_envelope() {
    let mut conn = history::open(&temp("merge")).unwrap();
    let mut board = closed_lane();
    board.apply(edge(T + 12_000, Focus::Local(key(42))));
    board.apply(edge(T + 20_000, Focus::None));
    history::write_settled(&mut conn, &board.take_settled()).unwrap();
    board.apply(edge(T + 40_000, Focus::Local(key(42))));
    let stored = history::read_stored(&conn, T, T + 100_000).unwrap();
    let history = History {
        version: 1,
        generated_at: T + 50_000,
        agents: board.agents().cloned().collect(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: board.focus().to_vec(),
    };
    let data = envelope_stored(history, &window(), &stored);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, 8_000]]));
}

#[test]
fn should_close_a_focus_span_at_the_next_edge_when_focus_moves() {
    let board = live_lane();
    let focus = vec![
        (T + 12_000, Focus::Local(key(42))),
        (T + 15_000, Focus::Local(key(43))),
        (T + 18_000, Focus::Local(key(42))),
        (T + 20_000, Focus::None),
    ];
    let data = envelope(&board, focus, &window(), T + 200_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, 3_000], [18_000, 2_000]]));
}

#[test]
fn should_clamp_a_focus_span_to_the_lane_bounds_when_focus_began_before_the_lane() {
    let board = board_of(vec![
        detect(42, 10_000),
        hook(42, "s1", Action::RunStart, 10_000),
        Event { at: T + 30_000, kind: EventKind::ProcessDeath(key(42)) },
    ]);
    let focus = vec![(T + 1_000, Focus::Local(key(42))), (T + 50_000, Focus::None)];
    let data = envelope(&board, focus, &window(), T + 200_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[10_000, 20_000]]));
}

#[test]
fn should_leave_the_tail_open_when_the_lane_is_live_and_the_window_reaches_now() {
    let board = live_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(42)))];
    let data = envelope(&board, focus, &window(), T + 100_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, null]]));
}

#[test]
fn should_close_the_tail_at_the_window_end_when_the_window_is_in_the_past() {
    let board = live_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(42)))];
    let data = envelope(&board, focus, &window(), T + 500_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, 88_000]]));
}

#[test]
fn should_close_the_tail_at_the_lane_end_when_the_lane_has_ended() {
    let board = closed_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(42)))];
    let data = envelope(&board, focus, &window(), T + 100_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, 18_000]]));
}

#[test]
fn should_not_attribute_focus_to_a_lane_of_another_process_when_keys_differ() {
    let board = live_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(99)))];
    let data = envelope(&board, focus, &window(), T + 100_000);
    assert_eq!(data["lanes"][0]["focus"], json!([]));
}

#[test]
fn should_emit_an_empty_focus_array_when_the_lane_never_held_focus() {
    let data = envelope(&live_lane(), Vec::new(), &window(), T + 100_000);
    assert_eq!(data["lanes"][0]["focus"], json!([]));
    assert_eq!(data["focus_remote"], json!([]));
}

#[test]
fn should_emit_focus_remote_spans_with_the_selector_when_focus_is_remote() {
    let focus = vec![
        (T + 5_000, Focus::Remote(remote(5))),
        (T + 9_000, Focus::Local(key(42))),
        (T + 20_000, Focus::Remote(remote(6))),
    ];
    let data = envelope(&live_lane(), focus, &window(), T + 100_000);
    assert_eq!(
        data["focus_remote"],
        json!([
            [5_000, 4_000, "host:h:boot:b:pid:5:start:7"],
            [20_000, null, "host:h:boot:b:pid:6:start:7"]
        ])
    );
}

#[test]
fn should_split_focus_across_lanes_when_one_process_has_two_sessions() {
    let board = board_of(vec![
        detect(42, 0),
        hook(42, "s1", Action::RunStart, 1_000),
        hook(42, "s1", Action::RunEnd, 3_000),
        hook(42, "s2", Action::SessionStart, 10_000),
        hook(42, "s2", Action::RunStart, 11_000),
    ]);
    let focus = vec![
        (T + 500, Focus::Local(key(42))),
        (T + 2_000, Focus::None),
        (T + 12_000, Focus::Local(key(42))),
    ];
    let data = envelope(&board, focus, &window(), T + 100_000);
    let lanes = data["lanes"].as_array().unwrap();
    assert_eq!(lanes.len(), 2);
    assert_eq!(lanes[0]["focus"], json!([[500, 1_500]]));
    assert_eq!(lanes[1]["focus"], json!([[12_000, null]]));
}

#[test]
fn should_keep_same_millisecond_edges_distinct_when_focus_moves_twice_in_one_millisecond() {
    let mut conn = history::open(&temp("same_ms")).unwrap();
    let mut board = Switchboard::new();
    assert!(board.apply(edge(10, Focus::Local(key(1)))));
    assert!(board.apply(edge(10, Focus::Local(key(2)))));
    assert!(board.apply(edge(10, Focus::Local(key(1)))));
    history::write_settled(&mut conn, &board.take_settled()).unwrap();
    let stored = history::read_stored(&conn, 0, 100).unwrap();
    assert_eq!(
        stored.focus,
        vec![
            (10, Focus::Local(key(1))),
            (11, Focus::Local(key(2))),
            (12, Focus::Local(key(1)))
        ]
    );
    assert_eq!(board.focus().last(), Some(&(12, Focus::Local(key(1)))));
}
