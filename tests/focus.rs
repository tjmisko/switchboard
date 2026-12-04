#![cfg(feature = "history")]
mod common;

use serde_json::json;
use std::path::PathBuf;
use switchboard::{
    Harness, Process, Switchboard,
    federation::RemoteKey,
    history::{self, EdgeLog},
    model::events::{Action, Event, EventKind, Focus, Hook},
    process::ProcessKey,
    view::{History, Window, envelope_stored, envelope_with},
    wire,
};

const T: i64 = 1_700_000_000_000;

fn process(pid: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 0,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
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

trait EdgeTest {
    fn apply(&mut self, event: Event) -> bool;
    fn take_settled(&mut self) -> switchboard::settled::Settled;
    fn focus_around(&self, start: i64, end: i64) -> Vec<(i64, Focus)>;
}

impl EdgeTest for EdgeLog {
    fn apply(&mut self, event: Event) -> bool {
        let EventKind::Focus(target) = event.kind else {
            panic!("not a focus edge")
        };
        self.push(event.at, history::Edge::Focus(target))
    }

    fn take_settled(&mut self) -> switchboard::settled::Settled {
        let new = self.take_new();
        switchboard::settled::Settled {
            activity: new.activity,
            focus: new.focus,
            ..Default::default()
        }
    }

    fn focus_around(&self, start: i64, end: i64) -> Vec<(i64, Focus)> {
        self.around(start, end).focus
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
            key: Some(key(pid).into()),
            session: session.into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: true,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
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
    let dir = common::scratch(format!("switchboard-focus-{}-{name}", std::process::id()));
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

fn envelope(
    board: &Switchboard,
    focus: Vec<(i64, Focus)>,
    window: &Window,
    now: i64,
) -> serde_json::Value {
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
        Event {
            at: T + 30_000,
            kind: EventKind::ProcessDeath(key(42)),
        },
    ])
}

fn live_lane() -> Switchboard {
    board_of(vec![
        detect(42, 0),
        hook(42, "s1", Action::RunStart, 10_000),
    ])
}

#[test]
fn should_record_one_edge_when_focus_moves_to_a_local_session() {
    let mut board = EdgeLog::new();
    assert!(board.apply(edge(10, Focus::Local(key(1).into()))));
    assert_eq!(board.focus(), &[(10, Focus::Local(key(1).into()))]);
}

#[test]
fn should_ignore_an_edge_when_it_repeats_the_last_target() {
    let mut board = EdgeLog::new();
    board.apply(edge(10, Focus::Local(key(1).into())));
    assert!(!board.apply(edge(20, Focus::Local(key(1).into()))));
    assert_eq!(board.focus().len(), 1);
}

#[test]
fn should_ignore_an_edge_when_it_is_older_than_the_last_edge() {
    let mut board = EdgeLog::new();
    board.apply(edge(30, Focus::Local(key(1).into())));
    assert!(!board.apply(edge(10, Focus::Local(key(2).into()))));
    assert_eq!(board.focus(), &[(30, Focus::Local(key(1).into()))]);
}

#[test]
fn should_record_a_none_edge_when_focus_leaves_all_agents() {
    let mut board = EdgeLog::new();
    board.apply(edge(10, Focus::Local(key(1).into())));
    assert!(board.apply(edge(20, Focus::None)));
    assert_eq!(board.focus().back(), Some(&(20, Focus::None)));
}

#[test]
fn should_accept_a_none_edge_when_the_board_has_no_edges_yet() {
    let mut board = EdgeLog::new();
    assert!(board.apply(edge(10, Focus::None)));
    assert_eq!(board.focus(), &[(10, Focus::None)]);
}

#[test]
fn should_record_a_remote_edge_when_focus_moves_to_a_remote_session() {
    let mut board = EdgeLog::new();
    assert!(board.apply(edge(10, Focus::Remote(remote(5)))));
    assert!(board.apply(edge(20, Focus::Remote(remote(6)))));
    assert_eq!(board.focus()[1], (20, Focus::Remote(remote(6))));
}

#[test]
fn should_move_new_edges_into_settled_exactly_once_when_settled_twice() {
    let mut board = EdgeLog::new();
    board.apply(edge(10, Focus::Local(key(1).into())));
    assert_eq!(
        board.take_settled().focus,
        vec![(10, Focus::Local(key(1).into()))]
    );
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
    let mut board = EdgeLog::new();
    board.apply(edge(10, Focus::Local(key(1).into())));
    board.apply(edge(20, Focus::Remote(remote(5))));
    board.apply(edge(30, Focus::None));
    history::write_settled(&mut conn, &board.take_settled()).unwrap();
    let stored = history::read_stored(&conn, 0, 100).unwrap();
    assert_eq!(
        stored.focus,
        vec![
            (10, Focus::Local(key(1).into())),
            (20, Focus::Remote(remote(5))),
            (30, Focus::None)
        ]
    );
}

#[test]
fn should_include_the_last_edge_before_the_window_when_reading_a_window() {
    let mut conn = history::open(&temp("before")).unwrap();
    let mut board = EdgeLog::new();
    board.apply(edge(10, Focus::Local(key(1).into())));
    board.apply(edge(20, Focus::Local(key(2).into())));
    board.apply(edge(60, Focus::None));
    board.apply(edge(90, Focus::Local(key(3).into())));
    history::write_settled(&mut conn, &board.take_settled()).unwrap();
    let stored = history::read_stored(&conn, 30, 70).unwrap();
    assert_eq!(
        stored.focus,
        vec![
            (20, Focus::Local(key(2).into())),
            (60, Focus::None),
            (90, Focus::Local(key(3).into()))
        ]
    );
}

#[test]
fn should_not_duplicate_edges_when_the_same_settled_batch_is_written_twice() {
    let mut conn = history::open(&temp("twice")).unwrap();
    let mut board = EdgeLog::new();
    board.apply(edge(10, Focus::Local(key(1).into())));
    board.apply(edge(20, Focus::None));
    let settled = board.take_settled();
    history::write_settled(&mut conn, &settled).unwrap();
    history::write_settled(&mut conn, &settled).unwrap();
    assert_eq!(history::read_stored(&conn, 0, 100).unwrap().focus.len(), 2);
}

#[test]
fn should_merge_stored_and_in_memory_edges_without_duplicates_when_building_the_envelope() {
    let mut conn = history::open(&temp("merge")).unwrap();
    let board = closed_lane();
    let mut log = EdgeLog::new();
    log.apply(edge(T + 12_000, Focus::Local(key(42).into())));
    log.apply(edge(T + 20_000, Focus::None));
    history::write_settled(&mut conn, &log.take_settled()).unwrap();
    log.apply(edge(T + 40_000, Focus::Local(key(42).into())));
    let stored = history::read_stored(&conn, T, T + 100_000).unwrap();
    let history = History {
        version: 1,
        generated_at: T + 50_000,
        agents: board.agents().cloned().collect(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: log.focus().iter().cloned().collect(),
    };
    let data = envelope_stored(history, &window(), &stored);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, 8_000]]));
}

#[test]
fn should_close_a_focus_span_at_the_next_edge_when_focus_moves() {
    let board = live_lane();
    let focus = vec![
        (T + 12_000, Focus::Local(key(42).into())),
        (T + 15_000, Focus::Local(key(43).into())),
        (T + 18_000, Focus::Local(key(42).into())),
        (T + 20_000, Focus::None),
    ];
    let data = envelope(&board, focus, &window(), T + 200_000);
    assert_eq!(
        data["lanes"][0]["focus"],
        json!([[12_000, 3_000], [18_000, 2_000]])
    );
}

#[test]
fn should_clamp_a_focus_span_to_the_lane_bounds_when_focus_began_before_the_lane() {
    let board = board_of(vec![
        detect(42, 10_000),
        hook(42, "s1", Action::RunStart, 10_000),
        Event {
            at: T + 30_000,
            kind: EventKind::ProcessDeath(key(42)),
        },
    ]);
    let focus = vec![
        (T + 1_000, Focus::Local(key(42).into())),
        (T + 50_000, Focus::None),
    ];
    let data = envelope(&board, focus, &window(), T + 200_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[10_000, 20_000]]));
}

#[test]
fn should_leave_the_tail_open_when_the_lane_is_live_and_the_window_reaches_now() {
    let board = live_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(42).into()))];
    let data = envelope(&board, focus, &window(), T + 100_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, null]]));
}

#[test]
fn should_close_the_tail_at_the_window_end_when_the_window_is_in_the_past() {
    let board = live_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(42).into()))];
    let data = envelope(&board, focus, &window(), T + 500_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, 88_000]]));
}

#[test]
fn should_close_the_tail_at_the_lane_end_when_the_lane_has_ended() {
    let board = closed_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(42).into()))];
    let data = envelope(&board, focus, &window(), T + 100_000);
    assert_eq!(data["lanes"][0]["focus"], json!([[12_000, 18_000]]));
}

#[test]
fn should_not_attribute_focus_to_a_lane_of_another_process_when_keys_differ() {
    let board = live_lane();
    let focus = vec![(T + 12_000, Focus::Local(key(99).into()))];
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
        (T + 9_000, Focus::Local(key(42).into())),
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
        (T + 500, Focus::Local(key(42).into())),
        (T + 2_000, Focus::None),
        (T + 12_000, Focus::Local(key(42).into())),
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
    let mut board = EdgeLog::new();
    assert!(board.apply(edge(10, Focus::Local(key(1).into()))));
    assert!(board.apply(edge(10, Focus::Local(key(2).into()))));
    assert!(board.apply(edge(10, Focus::Local(key(1).into()))));
    history::write_settled(&mut conn, &board.take_settled()).unwrap();
    let stored = history::read_stored(&conn, 0, 100).unwrap();
    assert_eq!(
        stored.focus,
        vec![
            (10, Focus::Local(key(1).into())),
            (11, Focus::Local(key(2).into())),
            (12, Focus::Local(key(1).into()))
        ]
    );
    assert_eq!(
        board.focus().back(),
        Some(&(12, Focus::Local(key(1).into())))
    );
}

fn flip(i: i64) -> Focus {
    if i % 2 == 0 {
        Focus::None
    } else {
        Focus::Local(key(1).into())
    }
}

#[test]
fn should_drop_flushed_focus_edges_from_memory_when_the_watermark_passes_them() {
    let mut board = EdgeLog::new();
    for at in [10, 20, 30] {
        board.apply(edge(at, flip(at / 10)));
    }
    board.trim_flushed(i64::MIN, 20);
    assert_eq!(board.focus(), &[(30, flip(3))]);
}

#[test]
fn should_keep_the_last_focus_edge_when_every_edge_is_flushed() {
    let mut board = EdgeLog::new();
    for at in [10, 20, 30] {
        board.apply(edge(at, flip(at / 10)));
    }
    board.trim_flushed(i64::MIN, 1_000);
    assert_eq!(board.focus(), &[(30, flip(3))]);
    assert!(!board.apply(edge(40, flip(3))));
}

fn open_history(path: PathBuf) -> history::History {
    history::History::open_at(&switchboard::config::Record::History, path).0
}

fn flush_pending(history: &mut history::History) {
    history.record(switchboard::settled::Settled::default(), Vec::new());
}

fn kept_focus_edges(history: &history::History) -> usize {
    history.edges_around(0, 100).focus.len()
}

#[test]
fn should_keep_unflushed_focus_edges_when_the_flush_fails() {
    let dir = temp("fails").parent().unwrap().to_path_buf();
    let blocker = dir.join("blocked");
    std::fs::write(&blocker, "").unwrap();
    let mut history = open_history(blocker.join("history.sqlite"));
    for at in [10, 20, 30] {
        history.edge(at, history::Edge::Focus(flip(at / 10)));
    }
    std::thread::sleep(std::time::Duration::from_millis(1_500));
    flush_pending(&mut history);
    assert_eq!(kept_focus_edges(&history), 3);
}

#[test]
fn should_advance_the_focus_watermark_only_after_the_flush_commits() {
    let path = temp("watermark");
    let mut lock = history::open(&path).unwrap();
    let held = lock
        .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
        .unwrap();
    let mut history = open_history(path.clone());
    history.edge(10, history::Edge::Focus(flip(1)));
    history.edge(20, history::Edge::Focus(flip(2)));
    std::thread::sleep(std::time::Duration::from_millis(1_500));
    flush_pending(&mut history);
    assert_eq!(kept_focus_edges(&history), 2);
    held.commit().unwrap();
    drop(lock);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while kept_focus_edges(&history) > 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
        flush_pending(&mut history);
    }
    assert_eq!(kept_focus_edges(&history), 1);
    let conn = history::open(&path).unwrap();
    assert_eq!(history::read_stored(&conn, 0, 100).unwrap().focus.len(), 2);
}

#[test]
fn should_build_the_same_timeline_when_part_of_the_focus_edges_is_flushed_and_trimmed() {
    let edges = [
        (T + 12_000, Focus::Local(key(42).into())),
        (T + 20_000, Focus::None),
        (T + 40_000, Focus::Local(key(42).into())),
        (T + 60_000, Focus::None),
        (T + 80_000, Focus::Local(key(42).into())),
    ];
    let board = closed_lane();
    let mut whole = EdgeLog::new();
    let mut split = EdgeLog::new();
    let mut conn = history::open(&temp("straddle")).unwrap();
    for (i, (at, target)) in edges.iter().enumerate() {
        whole.apply(edge(*at, target.clone()));
        split.apply(edge(*at, target.clone()));
        if i == 2 {
            history::write_settled(&mut conn, &split.take_settled()).unwrap();
        }
    }
    split.trim_flushed(i64::MIN, T + 40_000);
    assert_eq!(split.focus().len(), 2);
    for (start, end) in [
        (T, T + 100_000),
        (T + 30_000, T + 70_000),
        (T + 90_000, T + 95_000),
    ] {
        let window = Window {
            day: "test".into(),
            start,
            end,
        };
        let build = |log: &EdgeLog, stored| {
            let history = History {
                version: 1,
                generated_at: T + 100_000,
                agents: board.agents().cloned().collect(),
                usage: Vec::new(),
                activity: Vec::new(),
                focus: log.focus_around(start, end),
            };
            envelope_stored(history, &window, &stored)
        };
        let empty =
            history::read_stored(&history::open(&temp("empty")).unwrap(), start, end).unwrap();
        let stored = history::read_stored(&conn, start, end).unwrap();
        assert_eq!(build(&split, stored), build(&whole, empty));
    }
}

#[test]
fn should_copy_no_focus_edges_except_the_bracketing_ones_when_the_window_is_a_past_day() {
    let mut board = EdgeLog::new();
    for i in 1..=100 {
        board.apply(edge(i * 10, flip(i)));
    }
    let around = board.focus_around(500, 520);
    let ats: Vec<_> = around.iter().map(|e| e.0).collect();
    assert_eq!(ats, vec![490, 500, 510, 520]);
    assert_eq!(
        board
            .focus_around(0, 5)
            .iter()
            .map(|e| e.0)
            .collect::<Vec<_>>(),
        vec![10]
    );
    assert_eq!(
        board
            .focus_around(2_000, 3_000)
            .iter()
            .map(|e| e.0)
            .collect::<Vec<_>>(),
        vec![1_000]
    );
}

#[test]
fn should_evict_the_oldest_focus_edge_when_the_fallback_cap_is_reached() {
    let mut board = EdgeLog::new();
    for i in 1..=100_001 {
        board.apply(edge(i, flip(i)));
    }
    assert_eq!(board.focus().len(), 100_000);
    assert_eq!(board.focus().front().map(|e| e.0), Some(2));
    assert_eq!(board.focus().back().map(|e| e.0), Some(100_001));
}
