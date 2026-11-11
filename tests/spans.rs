use switchboard::{
    Harness, Process, Switchboard,
    agents::Agent,
    events::{Action, ChildObservation, Event, EventKind, Hook},
    history::{self, Record},
    process::ProcessKey,
    spans::Spans,
    stored::RunRow,
    view::{History, Window, envelope_stored, envelope_with},
};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

const T: i64 = 1_700_000_000_000;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-spans-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn process(pid: i32, tty: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    }
}

fn key(pid: i32) -> ProcessKey {
    process(pid, 0).process_key()
}

fn detect(pid: i32, tty: i32, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::ProcessDetect(process(pid, tty)),
    }
}

fn hook(pid: i32, session: &str, writer: &str, action: Action, correlation: Option<&str>, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::Hook(Hook {
            key: Some(key(pid)),
            session: session.into(),
            writer: writer.into(),
            correlation: correlation.map(Into::into),
            action,
            user_input: true,
            label: None,
            tool: None,
            hint: false,
        }),
    }
}

fn root(pid: i32, session: &str, action: Action, at: i64) -> Event {
    hook(pid, session, "", action, None, at)
}

fn scenario() -> Vec<Event> {
    vec![
        detect(42, 1, 0),
        detect(43, 2, 500),
        root(42, "s1", Action::RunStart, 1_000),
        Event { at: T + 1_000, kind: EventKind::Activity { active: true } },
        root(42, "s1", Action::RunEnd, 3_000),
        root(42, "s1", Action::RunStart, 4_000),
        hook(42, "s1", "", Action::AttentionRaise, Some("q"), 6_000),
        hook(42, "s1", "", Action::AttentionClear, Some("q"), 7_000),
        root(42, "s1", Action::RunEnd, 8_000),
        Event { at: T + 9_000, kind: EventKind::Activity { active: false } },
        root(42, "s2", Action::SessionStart, 10_000),
        root(42, "s2", Action::RunStart, 11_000),
        Event { at: T + 11_000, kind: EventKind::Activity { active: true } },
        Event { at: T + 20_000, kind: EventKind::HerdrStatus(HashMap::from([(1, 2)])) },
        Event { at: T + 30_000, kind: EventKind::HerdrStatus(HashMap::new()) },
        root(43, "b1", Action::RunStart, 50_000),
        root(43, "b1", Action::RunEnd, 60_000),
        root(43, "b1", Action::RunStart, 70_000),
        Event {
            at: T + 120_000,
            kind: EventKind::ChildObserved(ChildObservation {
                key: key(43),
                session: "b1".into(),
                id: "kid".into(),
                label: "worker".into(),
                start: T + 120_000,
                last_activity: T + 124_000,
                end: Some(T + 125_000),
            }),
        },
        hook(43, "b1", "w1", Action::AttentionRaise, Some("c1"), 125_000),
        hook(43, "b1", "w1", Action::AttentionClear, Some("c1"), 126_000),
        Event { at: T + 130_000, kind: EventKind::ProcessDeath(key(42)) },
        Event { at: T + 200_000, kind: EventKind::Tick },
    ]
}

fn board_of(events: Vec<Event>) -> Switchboard {
    let mut board = Switchboard::new();
    for event in events {
        board.apply(event);
    }
    board
}

fn store(name: &str) -> (PathBuf, rusqlite::Connection) {
    let path = temp(name).join("history.sqlite");
    let conn = history::open(&path).unwrap();
    (path, conn)
}

fn persist(board: &mut Switchboard, conn: &mut rusqlite::Connection) {
    history::write(conn, &board.take_closed()).unwrap();
    history::write_settled(conn, &board.take_settled()).unwrap();
}

fn pruned(board: &Switchboard) -> Vec<Agent> {
    fn strip(spans: &mut Spans) {
        spans.settled.clear();
        spans.activity.retain(|s| s.end.is_none());
        spans.attention.retain(|s| s.end.is_none());
    }
    board
        .agents()
        .filter(|a| a.ended_at.is_none())
        .cloned()
        .map(|mut agent| {
            agent.previous.clear();
            strip(&mut agent.spans);
            agent
        })
        .collect()
}

fn history_of(agents: Vec<Agent>, activity: Vec<(i64, bool)>, generated_at: i64) -> History {
    History {
        version: 1,
        generated_at,
        agents,
        usage: Vec::new(),
        activity,
        focus: Vec::new(),
    }
}

fn full_envelope(board: &Switchboard, window: &Window, now: i64) -> serde_json::Value {
    let agents = board.agents().cloned().collect();
    envelope_with(history_of(agents, board.activity().iter().copied().collect(), now), window, &[])
}

fn stored_envelope(
    board: &Switchboard,
    conn: &rusqlite::Connection,
    window: &Window,
    now: i64,
) -> serde_json::Value {
    let last: Vec<_> = board.activity().back().copied().into_iter().collect();
    let stored = history::read_stored(conn, window.start, window.end).unwrap();
    envelope_stored(history_of(pruned(board), last, now), window, &stored)
}

fn assert_same(name: &str, window: Window, now: i64) {
    let mut board = board_of(scenario());
    let (_, mut conn) = store(name);
    persist(&mut board, &mut conn);
    let full = full_envelope(&board, &window, now);
    let merged = stored_envelope(&board, &conn, &window, now);
    assert!(full["lanes"].as_array().unwrap().len() == 3);
    assert_eq!(merged, full);
    let bare = envelope_stored(
        history_of(pruned(&board), Vec::new(), now),
        &window,
        &Default::default(),
    );
    assert_ne!(bare, full);
}

#[test]
fn should_build_the_same_timeline_envelope_from_sqlite_plus_the_live_board_as_from_the_full_board_for_a_past_window() {
    let hour = 3_600_000;
    assert_same("past", Window::utc(T, T + hour).unwrap(), T + 2 * hour);
}

#[test]
fn should_build_the_same_envelope_for_a_window_that_cuts_through_the_runs() {
    let hour = 3_600_000;
    assert_same("cut", Window::utc(T + 5_000, T + 126_500).unwrap(), T + 2 * hour);
}

#[test]
fn should_build_the_same_envelope_for_a_window_that_contains_a_still_running_agent() {
    let hour = 3_600_000;
    let window = Window::utc(T, T + hour).unwrap();
    assert_same("running", window.clone(), T + 210_000);
    let board = board_of(scenario());
    let data = full_envelope(&board, &window, T + 210_000);
    assert!(data["lanes"].as_array().unwrap().iter().any(|lane| lane["end"].is_null()));
}

#[test]
fn should_draw_a_span_once_when_it_is_both_open_in_memory_and_closed_in_sqlite() {
    let hour = 3_600_000;
    let window = Window::utc(T, T + hour).unwrap();
    let mut board = board_of(scenario());
    let (_, mut conn) = store("once");
    persist(&mut board, &mut conn);
    let stored = history::read_stored(&conn, window.start, window.end).unwrap();
    let agents = board.agents().cloned().collect();
    let both = envelope_stored(
        history_of(agents, board.activity().iter().copied().collect(), T + 2 * hour),
        &window,
        &stored,
    );
    assert_eq!(both, full_envelope(&board, &window, T + 2 * hour));
}

#[test]
fn should_keep_a_session_s_lane_after_the_session_rotates_into_previous() {
    let hour = 3_600_000;
    let window = Window::utc(T, T + hour).unwrap();
    let mut board = board_of(scenario()[..13].to_vec());
    let (_, mut conn) = store("rotate");
    persist(&mut board, &mut conn);
    let live = pruned(&board);
    assert!(live[0].previous.is_empty());
    let stored = history::read_stored(&conn, window.start, window.end).unwrap();
    let data = envelope_stored(history_of(live, Vec::new(), T + 20_000), &window, &stored);
    let ids: Vec<_> = data["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|lane| lane["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec!["s1", "s2", "pid:43:1:00000000000000000000000000000001"]);
}

#[test]
fn should_record_lane_metadata_changes_when_title_session_or_end_change() {
    let (_, mut conn) = store("lane");
    let mut board = board_of(vec![detect(42, 1, 0)]);
    let row = |conn: &rusqlite::Connection| -> (String, Option<String>, Option<i64>) {
        conn.query_row("SELECT title, session, ended_at FROM agents", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap()
    };
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn), ("claude".into(), None, None));
    board.apply(root(42, "s1", Action::SessionStart, 10));
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn), ("claude".into(), Some("s1".into()), None));
    board.apply(Event {
        at: T + 20,
        kind: EventKind::Named { key: key(42), name: "plan".into() },
    });
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn).0, "plan");
    board.apply(Event { at: T + 30, kind: EventKind::ProcessDeath(key(42)) });
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn), ("plan".into(), Some("s1".into()), Some(T + 30)));
    let count: i64 = conn.query_row("SELECT count(*) FROM agents", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
}

#[test]
fn should_send_each_run_once_when_settled_runs_are_taken_after_every_event() {
    let mut board = Switchboard::new();
    let mut taken = Vec::new();
    for event in scenario() {
        board.apply(event);
        taken.extend(board.take_settled().runs);
    }
    let mut once = board_of(scenario()).take_settled().runs;
    let order = |a: &RunRow, b: &RunRow| (a.key.pid, a.start).cmp(&(b.key.pid, b.start));
    taken.sort_by(order);
    once.sort_by(order);
    assert_eq!(taken, once);
    assert!(!taken.is_empty());
}

#[test]
fn should_hold_runs_back_when_the_agent_has_no_session_yet() {
    let mut board = board_of(vec![detect(42, 1, 0), Event { at: T + 400_000, kind: EventKind::Tick }]);
    assert!(board.take_settled().runs.is_empty());
    board.apply(Event { at: T + 500_000, kind: EventKind::ProcessDeath(key(42)) });
    let settled = board.take_settled();
    assert_eq!(settled.runs.len(), 1);
    assert_eq!(settled.runs[0].session, "");
}

#[test]
fn should_draw_an_agent_that_ended_without_a_session_from_sqlite() {
    let window = Window::utc(T, T + 600_000).unwrap();
    let mut board = board_of(vec![
        detect(42, 1, 0),
        Event { at: T + 5_000, kind: EventKind::ProcessDeath(key(42)) },
    ]);
    let (_, mut conn) = store("unbound");
    persist(&mut board, &mut conn);
    let full = full_envelope(&board, &window, T + 10_000);
    assert_eq!(full["lanes"].as_array().unwrap().len(), 1);
    assert_eq!(stored_envelope(&board, &conn, &window, T + 10_000), full);
}

#[test]
fn should_write_nothing_new_when_the_same_settled_rows_are_written_again() {
    let mut board = board_of(scenario());
    let (_, mut conn) = store("again");
    let settled = board.take_settled();
    history::write_settled(&mut conn, &settled).unwrap();
    let count = |conn: &rusqlite::Connection| -> Vec<i64> {
        ["agents", "runs", "child_attention", "activity_edges"]
            .iter()
            .map(|table| {
                conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
            })
            .collect()
    };
    let first = count(&conn);
    assert!(first.iter().all(|n| *n > 0));
    history::write_settled(&mut conn, &settled).unwrap();
    assert_eq!(count(&conn), first);
}

#[test]
fn should_return_an_empty_window_without_error_when_the_database_is_missing() {
    let path = temp("absent").join("absent.sqlite");
    let stored = history::read_stored_file(&path, T, T + 1000);
    assert!(stored.runs.is_empty() && stored.agents.is_empty() && stored.activity.is_empty());
}

#[test]
fn should_add_the_new_tables_when_a_version_3_database_is_opened() {
    let path = temp("migrate").join("history.sqlite");
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch("CREATE TABLE tz_changes (at INTEGER NOT NULL, offset_seconds INTEGER NOT NULL, name TEXT NOT NULL); PRAGMA user_version = 3;")
        .unwrap();
    drop(old);
    let conn = history::open(&path).unwrap();
    let stored = history::read_stored(&conn, 0, 1000).unwrap();
    assert!(stored.runs.is_empty());
}

#[test]
fn should_write_settled_rows_through_the_history_thread() {
    let path = temp("thread").join("history.sqlite");
    let (sender, thread) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    let mut board = board_of(scenario());
    sender.send(Record::Settled(board.take_settled())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let stored = history::read_stored_file(&path, T, T + 3_600_000);
        if !stored.runs.is_empty() && !stored.activity.is_empty() {
            assert_eq!(stored.agents.len(), 2);
            break;
        }
        assert!(Instant::now() < deadline, "rows never arrived");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(sender);
    thread.join().unwrap();
}

#[test]
fn should_not_send_settled_rows_for_events_that_change_nothing() {
    let mut board = board_of(scenario());
    assert!(!board.take_settled().is_empty());
    assert!(board.take_settled().is_empty());
}

fn backdated() -> Vec<Event> {
    vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
        root(42, "s1", Action::RunEnd, 3_000),
        Event { at: T + 200_000, kind: EventKind::Tick },
        Event {
            at: T + 200_500,
            kind: EventKind::ChildObserved(ChildObservation {
                key: key(42),
                session: "s1".into(),
                id: "late".into(),
                label: "worker".into(),
                start: T + 200,
                last_activity: T + 600,
                end: Some(T + 600),
            }),
        },
        Event { at: T + 300_000, kind: EventKind::ProcessDeath(key(42)) },
        Event { at: T + 400_000, kind: EventKind::Tick },
    ]
}

fn stored_runs(conn: &rusqlite::Connection) -> Vec<(i64, i64, u8)> {
    conn.prepare("SELECT start, end, status FROM runs ORDER BY start")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn assert_no_overlap(runs: &[(i64, i64, u8)]) {
    assert!(runs.len() > 3, "{runs:?}");
    for pair in runs.windows(2) {
        assert!(pair[0].1 <= pair[1].0, "overlapping runs {runs:?}");
    }
}

#[test]
fn should_replace_sent_runs_when_a_backdated_child_reshapes_them() {
    let window = Window::utc(T, T + 3_600_000).unwrap();
    let now = T + 500_000;
    let mut board = Switchboard::new();
    let (_, mut conn) = store("backdated");
    for event in backdated() {
        board.apply(event);
        persist(&mut board, &mut conn);
    }
    let runs_only = |mut data: serde_json::Value| {
        data["detail"]["agents"] = serde_json::Value::Null;
        for lane in data["lanes"].as_array_mut().unwrap() {
            lane["children"] = serde_json::Value::Null;
        }
        data
    };
    let full = runs_only(full_envelope(&board, &window, now));
    board.prune(i64::MAX);
    assert_eq!(board.agents().count(), 0);
    assert_no_overlap(&stored_runs(&conn));
    assert_eq!(runs_only(stored_envelope(&board, &conn, &window, now)), full);
}

#[test]
fn should_replace_sent_runs_when_revisions_are_merged_in_the_history_thread() {
    let path = temp("backdated-thread").join("history.sqlite");
    let (sender, thread) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    let mut board = Switchboard::new();
    for event in backdated() {
        board.apply(event);
        sender.send(Record::Settled(board.take_settled())).unwrap();
    }
    drop(sender);
    thread.join().unwrap();
    let conn = history::open(&path).unwrap();
    let expected = board_of(backdated()).take_settled().runs;
    let expected: Vec<_> = expected.iter().map(|r| (r.start, r.end, r.status)).collect();
    assert_no_overlap(&stored_runs(&conn));
    assert_eq!(stored_runs(&conn), expected);
}
