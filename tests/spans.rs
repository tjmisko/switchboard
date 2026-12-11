#![cfg(feature = "history")]
mod common;

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use switchboard::model::location::Location;
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    history::{self, Message},
    model::agents::Agent,
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
    model::live::LiveView,
    model::spans::Spans,
    process::ProcessKey,
    settled::RunRow,
    view::{History, Window, envelope_stored, envelope_with},
};

const T: i64 = 1_700_000_000_000;

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-spans-{}-{name}", std::process::id()));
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
        parent: None,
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

fn hook(
    pid: i32,
    session: &str,
    writer: &str,
    action: Action,
    correlation: Option<&str>,
    at: i64,
) -> Event {
    Event {
        at: T + at,
        kind: EventKind::Hook(Hook {
            key: Some(key(pid).into()),
            session: session.into(),
            writer: writer.into(),
            correlation: correlation.map(Into::into),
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

fn root(pid: i32, session: &str, action: Action, at: i64) -> Event {
    hook(pid, session, "", action, None, at)
}

fn scenario() -> Vec<Event> {
    vec![
        detect(42, 1, 0),
        detect(43, 2, 500),
        root(42, "s1", Action::RunStart, 1_000),
        Event {
            at: T + 1_000,
            kind: EventKind::Activity { active: true },
        },
        root(42, "s1", Action::RunEnd, 3_000),
        root(42, "s1", Action::RunStart, 4_000),
        hook(42, "s1", "", Action::AttentionRaise, Some("q"), 6_000),
        hook(42, "s1", "", Action::AttentionClear, Some("q"), 7_000),
        root(42, "s1", Action::RunEnd, 8_000),
        Event {
            at: T + 9_000,
            kind: EventKind::Activity { active: false },
        },
        root(42, "s2", Action::SessionStart, 10_000),
        root(42, "s2", Action::RunStart, 11_000),
        Event {
            at: T + 11_000,
            kind: EventKind::Activity { active: true },
        },
        Event {
            at: T + 20_000,
            kind: EventKind::StatusClaims(switchboard::model::events::StatusClaims {
                source: "herdr",
                claims: HashMap::from([(Location::Tty(1), Status::Idle)]),
            }),
        },
        Event {
            at: T + 30_000,
            kind: EventKind::StatusClaims(switchboard::model::events::StatusClaims {
                source: "herdr",
                claims: HashMap::new(),
            }),
        },
        root(43, "b1", Action::RunStart, 50_000),
        root(43, "b1", Action::RunEnd, 60_000),
        root(43, "b1", Action::RunStart, 70_000),
        Event {
            at: T + 120_000,
            kind: EventKind::ChildObserved(ChildObservation {
                key: key(43).into(),
                session: "b1".into(),
                id: "kid".into(),
                label: "worker".into(),
                start: T + 120_000,
                last_activity: T + 124_000,
                end: Some(T + 125_000),
                blocking: false,
                in_flight: false,
                kind: switchboard::model::events::ChildKind::Plain,
            }),
        },
        hook(43, "b1", "w1", Action::AttentionRaise, Some("c1"), 125_000),
        hook(43, "b1", "w1", Action::AttentionClear, Some("c1"), 126_000),
        Event {
            at: T + 130_000,
            kind: EventKind::ProcessDeath(key(42)),
        },
        Event {
            at: T + 200_000,
            kind: EventKind::Tick,
        },
    ]
}

fn scenario_edges() -> history::EdgeLog {
    let mut log = history::EdgeLog::new();
    for event in scenario() {
        if let EventKind::Activity { active } = event.kind {
            log.push(event.at, history::Edge::Activity(active));
        }
    }
    log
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

fn take_settled(board: &mut Switchboard) -> switchboard::settled::Settled {
    let mut settled = board.take_settled();
    let new = scenario_edges().take_new();
    settled.activity = new.activity;
    settled.focus = new.focus;
    settled
}

fn persist(board: &mut Switchboard, conn: &mut rusqlite::Connection) {
    history::write(conn, &board.take_closed()).unwrap();
    history::write_settled(conn, &take_settled(board)).unwrap();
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
    envelope_with(
        history_of(
            agents,
            scenario_edges().activity().iter().copied().collect(),
            now,
        ),
        window,
        &[],
    )
}

fn stored_envelope(
    board: &Switchboard,
    conn: &rusqlite::Connection,
    window: &Window,
    now: i64,
) -> serde_json::Value {
    let last: Vec<_> = scenario_edges()
        .activity()
        .back()
        .copied()
        .into_iter()
        .collect();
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
fn should_build_the_same_timeline_envelope_from_sqlite_plus_the_live_board_as_from_the_full_board_for_a_past_window()
 {
    let hour = 3_600_000;
    assert_same("past", Window::utc(T, T + hour).unwrap(), T + 2 * hour);
}

#[test]
fn should_build_the_same_envelope_for_a_window_that_cuts_through_the_runs() {
    let hour = 3_600_000;
    assert_same(
        "cut",
        Window::utc(T + 5_000, T + 126_500).unwrap(),
        T + 2 * hour,
    );
}

#[test]
fn should_build_the_same_envelope_for_a_window_that_contains_a_still_running_agent() {
    let hour = 3_600_000;
    let window = Window::utc(T, T + hour).unwrap();
    assert_same("running", window.clone(), T + 210_000);
    let board = board_of(scenario());
    let data = full_envelope(&board, &window, T + 210_000);
    assert!(
        data["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|lane| lane["end"].is_null())
    );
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
        history_of(
            agents,
            scenario_edges().activity().iter().copied().collect(),
            T + 2 * hour,
        ),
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
    assert_eq!(
        ids,
        vec!["s1", "s2", "pid:43:1:00000000000000000000000000000001"]
    );
}

#[test]
fn should_record_lane_metadata_changes_when_title_session_or_end_change() {
    let (_, mut conn) = store("lane");
    let mut board = board_of(vec![detect(42, 1, 0)]);
    let row = |conn: &rusqlite::Connection| -> (String, Option<String>, Option<i64>) {
        conn.query_row(
            "SELECT title, session, ended_at FROM harness_processes",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn), ("claude".into(), None, None));
    board.apply(root(42, "s1", Action::SessionStart, 10));
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn), ("claude".into(), Some("s1".into()), None));
    board.apply(Event {
        at: T + 20,
        kind: EventKind::Named {
            key: key(42).into(),
            name: "plan".into(),
        },
    });
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn).0, "plan");
    board.apply(Event {
        at: T + 30,
        kind: EventKind::ProcessDeath(key(42)),
    });
    persist(&mut board, &mut conn);
    assert_eq!(row(&conn), ("plan".into(), Some("s1".into()), Some(T + 30)));
    let count: i64 = conn
        .query_row("SELECT count(*) FROM harness_processes", [], |r| r.get(0))
        .unwrap();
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
    let order = |a: &RunRow, b: &RunRow| {
        (a.key.process().unwrap().pid, a.start).cmp(&(b.key.process().unwrap().pid, b.start))
    };
    taken.sort_by(order);
    once.sort_by(order);
    assert_eq!(taken, once);
    assert!(!taken.is_empty());
}

#[test]
fn should_hold_runs_back_when_the_agent_has_no_session_yet() {
    let mut board = board_of(vec![
        detect(42, 1, 0),
        Event {
            at: T + 400_000,
            kind: EventKind::Tick,
        },
    ]);
    assert!(board.take_settled().runs.is_empty());
    board.apply(Event {
        at: T + 500_000,
        kind: EventKind::ProcessDeath(key(42)),
    });
    let settled = board.take_settled();
    assert_eq!(settled.runs.len(), 1);
    assert_eq!(settled.runs[0].session, "");
}

#[test]
fn should_draw_an_agent_that_ended_without_a_session_from_sqlite() {
    let window = Window::utc(T, T + 600_000).unwrap();
    let mut board = board_of(vec![
        detect(42, 1, 0),
        Event {
            at: T + 5_000,
            kind: EventKind::ProcessDeath(key(42)),
        },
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
    let settled = take_settled(&mut board);
    history::write_settled(&mut conn, &settled).unwrap();
    let count = |conn: &rusqlite::Connection| -> Vec<i64> {
        [
            "harness_processes",
            "harness_sessions",
            "bindings",
            "runs",
            "child_attention",
            "activity_edges",
        ]
        .iter()
        .map(|table| {
            conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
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
    sender
        .send(Message::Settled(take_settled(&mut board)))
        .unwrap();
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
        Event {
            at: T + 200_000,
            kind: EventKind::Tick,
        },
        Event {
            at: T + 200_500,
            kind: EventKind::ChildObserved(ChildObservation {
                key: key(42).into(),
                session: "s1".into(),
                id: "late".into(),
                label: "worker".into(),
                start: T + 200,
                last_activity: T + 600,
                end: Some(T + 600),
                blocking: false,
                in_flight: false,
                kind: switchboard::model::events::ChildKind::Plain,
            }),
        },
        Event {
            at: T + 300_000,
            kind: EventKind::ProcessDeath(key(42)),
        },
        Event {
            at: T + 400_000,
            kind: EventKind::Tick,
        },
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
    assert_eq!(
        runs_only(stored_envelope(&board, &conn, &window, now)),
        full
    );
}

#[test]
fn should_replace_sent_runs_when_revisions_are_merged_in_the_history_thread() {
    let path = temp("backdated-thread").join("history.sqlite");
    let (sender, thread) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    let mut board = Switchboard::new();
    for event in backdated() {
        board.apply(event);
        sender.send(Message::Settled(board.take_settled())).unwrap();
    }
    drop(sender);
    thread.join().unwrap();
    let conn = history::open(&path).unwrap();
    let expected = board_of(backdated()).take_settled().runs;
    let expected: Vec<_> = expected
        .iter()
        .map(|r| (r.start, r.end, r.status))
        .collect();
    assert_no_overlap(&stored_runs(&conn));
    assert_eq!(stored_runs(&conn), expected);
}

fn plain(action: Action, writer: &str, call: Option<&str>) -> Hook {
    Hook {
        key: None,
        session: "s".into(),
        writer: writer.into(),
        correlation: call.map(str::to_owned),
        action,
        user_input: false,
        label: None,
        tool: None,
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

fn statuses(spans: &mut Spans, end: Option<i64>) -> Vec<(i64, Option<i64>, u8)> {
    spans.project(0, end, i64::MAX);
    spans
        .settled
        .iter()
        .chain(&spans.hot)
        .map(|r| (r.start, r.end, r.status as u8))
        .collect()
}

fn running() -> Spans {
    let mut spans = Spans::default();
    spans.apply(&plain(Action::RunStart, "", None), 1000);
    spans
}

#[test]
fn should_report_suspended_when_the_process_is_stopped_mid_turn() {
    let mut spans = running();
    assert!(spans.set_suspended(true, 2000));
    assert_eq!(spans.status(), Status::Suspended);
    assert!(spans.is_suspended());
}

#[test]
fn should_return_to_working_when_a_suspended_mid_turn_process_resumes() {
    let mut spans = running();
    spans.set_suspended(true, 2000);
    assert!(spans.set_suspended(false, 3000));
    assert_eq!(spans.status(), Status::Working);
    assert_eq!(
        statuses(&mut spans, Some(4000)),
        vec![
            (0, Some(1000), 0),
            (1000, Some(2000), 1),
            (2000, Some(3000), 5),
            (3000, Some(4000), 1)
        ]
    );
}

#[test]
fn should_return_to_permission_when_a_process_suspended_at_a_permission_prompt_resumes() {
    let mut spans = Spans::default();
    spans.apply(&plain(Action::AttentionRaise, "", Some("c")), 1000);
    spans.set_suspended(true, 2000);
    spans.set_suspended(false, 3000);
    let runs: Vec<u8> = statuses(&mut spans, Some(4000))
        .iter()
        .map(|r| r.2)
        .collect();
    assert_eq!(runs, vec![0, 3, 5, 3]);
}

#[test]
fn should_return_to_idle_when_a_process_suspended_while_idle_resumes() {
    let mut spans = running();
    spans.apply(&plain(Action::RunEnd, "", None), 1500);
    spans.set_suspended(true, 2000);
    spans.set_suspended(false, 3000);
    let runs: Vec<u8> = statuses(&mut spans, Some(4000))
        .iter()
        .map(|r| r.2)
        .collect();
    assert_eq!(runs, vec![0, 1, 2, 5, 2]);
}

#[test]
fn should_outrank_herdr_when_a_herdr_pane_reports_working_while_the_process_is_stopped() {
    let mut spans = Spans::default();
    spans.set_claim("herdr", Some(Status::Working), 1000);
    spans.set_suspended(true, 2000);
    assert_eq!(spans.status(), Status::Suspended);
    spans.set_suspended(false, 3000);
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_outrank_usage_limit_and_attention_when_stopped() {
    let mut spans = running();
    spans.apply(&plain(Action::RunLimited, "", None), 2000);
    assert_eq!(spans.status(), Status::Limited);
    spans.set_suspended(true, 3000);
    assert_eq!(spans.status(), Status::Suspended);
    let mut spans = Spans::default();
    spans.apply(&plain(Action::AttentionRaise, "", Some("c")), 1000);
    assert_eq!(spans.status(), Status::Permission);
    spans.set_suspended(true, 2000);
    assert_eq!(spans.status(), Status::Suspended);
}

#[test]
fn should_ignore_a_second_suspend_when_already_suspended() {
    let mut spans = running();
    assert!(spans.set_suspended(true, 2000));
    assert!(!spans.set_suspended(true, 2500));
    assert_eq!(spans.suspended.len(), 1);
    assert_eq!(spans.suspended[0].start, 2000);
}

#[test]
fn should_ignore_a_resume_when_not_suspended() {
    let mut spans = running();
    assert!(!spans.set_suspended(false, 2000));
    assert!(spans.suspended.is_empty());
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_clamp_the_start_to_the_previous_end_when_a_suspend_arrives_earlier_than_the_last_resume()
{
    let mut spans = Spans::default();
    spans.set_suspended(true, 2000);
    spans.set_suspended(false, 3000);
    spans.set_suspended(true, 2500);
    assert_eq!(spans.suspended[1].start, 3000);
    spans.set_suspended(false, 2600);
    assert_eq!(spans.suspended[1].end, Some(3000));
}

#[test]
fn should_close_the_suspended_span_at_death_when_the_process_dies_while_stopped() {
    let mut spans = running();
    spans.set_suspended(true, 2000);
    spans.close(5000);
    assert_eq!(spans.suspended[0].end, Some(5000));
    assert!(!spans.is_suspended());
    assert_eq!(spans.status(), Status::Unknown);
}

#[test]
fn should_keep_at_most_256_intervals_when_a_process_flaps_between_stopped_and_running() {
    let mut spans = Spans::default();
    for i in 0..300 {
        spans.set_suspended(true, i * 2);
        spans.set_suspended(false, i * 2 + 1);
    }
    assert_eq!(spans.suspended.len(), 256);
    assert_eq!(spans.suspended[0].start, 88);
}

#[test]
fn should_agree_between_status_and_the_last_projected_run_when_suspended_over_each_status() {
    let build: Vec<fn(&mut Spans)> = vec![
        |s| {
            s.apply(&plain(Action::RunStart, "", None), 1000);
        },
        |s| {
            s.apply(&plain(Action::RunStart, "", None), 1000);
            s.apply(&plain(Action::RunEnd, "", None), 1500);
        },
        |s| {
            s.apply(&plain(Action::AttentionRaise, "", Some("c")), 1000);
        },
        |s| {
            s.apply(&plain(Action::RunStart, "", None), 1000);
            s.apply(&plain(Action::RunStart, "kid", None), 1100);
            s.apply(&plain(Action::RunEnd, "", None), 1200);
        },
        |s| {
            s.apply(&plain(Action::RunStart, "", None), 1000);
            s.apply(&plain(Action::RunLimited, "", None), 1500);
        },
    ];
    for setup in build {
        let mut spans = Spans::default();
        setup(&mut spans);
        spans.set_suspended(true, 2000);
        let last = statuses(&mut spans, None).last().copied().unwrap();
        assert_eq!(last.2, spans.status() as u8);
        assert_eq!(last.2, 5);
    }
}

#[test]
fn should_list_suspended_as_the_deciding_evidence_when_explaining_a_stopped_process() {
    let mut spans = running();
    spans.set_suspended(true, 2000);
    let e = spans.explain();
    assert_eq!(e.status, Status::Suspended);
    let deciding = e.deciding.unwrap();
    assert_eq!(
        (deciding.kind, deciding.status, deciding.start),
        ("suspended", Status::Suspended, 2000)
    );
    assert_eq!(e.rest[0].kind, "activity");
}

fn suspend(pid: i32, suspended: bool, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::ProcessSuspend {
            key: key(pid),
            suspended,
        },
    }
}

fn live_status(board: &Switchboard) -> (u8, i64) {
    let t = &LiveView::new(board, 1, T + 1_000_000).targets[0];
    (t.status as u8, t.status_since)
}

fn live_target(board: &Switchboard) -> serde_json::Value {
    LiveView::new(board, 1, T + 1_000_000).json()["targets"][0].clone()
}

#[test]
fn should_mark_the_agent_suspended_in_the_live_view_when_a_process_suspend_event_arrives() {
    let mut board = board_of(vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
    ]);
    assert_eq!(live_target(&board)["suspended"], false);
    assert!(board.apply(suspend(42, true, 2_000)));
    let t = live_target(&board);
    assert_eq!(
        (t["status"].clone(), t["status_name"].clone()),
        (1.into(), "working".into())
    );
    assert_eq!(
        (t["suspended"].clone(), t["status_since"].clone()),
        (true.into(), (T + 2_000).into())
    );
    assert!(board.apply(suspend(42, false, 3_000)));
    let t = live_target(&board);
    assert_eq!(
        (t["status"].clone(), t["suspended"].clone()),
        (1.into(), false.into())
    );
    assert_eq!(t["status_since"], T + 3_000);
}

#[test]
fn should_ignore_process_suspend_when_the_key_is_unknown_or_the_agent_has_ended() {
    let mut board = board_of(vec![detect(42, 1, 0)]);
    assert!(!board.apply(suspend(99, true, 1_000)));
    board.apply(Event {
        at: T + 2_000,
        kind: EventKind::ProcessDeath(key(42)),
    });
    assert!(!board.apply(suspend(42, true, 3_000)));
    assert!(board.agents().all(|a| !a.spans.is_suspended()));
}

fn assert_rotated_suspension(board: &Switchboard, pid: i32) {
    let a = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == pid))
        .unwrap();
    let mut archived = a.previous.last().unwrap().1.clone();
    let runs = statuses(&mut archived, Some(T + 3_000));
    assert_eq!(
        runs.last(),
        Some(&(T + 2_000, Some(T + 3_000), 5)),
        "{runs:?}"
    );
    assert_eq!(a.spans.suspended[0].start, T + 3_000);
}

#[test]
fn should_keep_the_session_suspended_when_a_session_start_rotation_lands_after_the_suspend() {
    let mut board = board_of(vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
        suspend(42, true, 2_000),
        root(42, "s2", Action::SessionStart, 3_000),
    ]);
    assert_eq!(live_target(&board)["suspended"], true);
    assert_rotated_suspension(&board, 42);
    assert!(board.apply(suspend(42, false, 4_000)));
    assert_eq!(live_status(&board).0, 0);
    let board = board_of(vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
        detect(43, 2, 0),
        root(43, "s2", Action::RunStart, 1_000),
        suspend(42, true, 2_000),
        root(43, "s1", Action::SessionStart, 3_000),
    ]);
    let a = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert!(a.spans.is_suspended());
    assert_rotated_suspension(&board, 42);
}

#[test]
fn should_store_a_status_5_run_when_a_suspended_interval_settles() {
    let mut board = board_of(vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
        suspend(42, true, 2_000),
        suspend(42, false, 3_000),
        Event {
            at: T + 500_000,
            kind: EventKind::Tick,
        },
    ]);
    let runs = board.take_settled().runs;
    let got: Vec<(i64, i64, u8)> = runs.iter().map(|r| (r.start, r.end, r.status)).collect();
    assert!(got.contains(&(T + 2_000, T + 3_000, 5)), "{got:?}");
}

#[test]
fn should_stay_suspended_when_a_session_end_hook_arrives_while_the_process_is_stopped() {
    let mut board = board_of(vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
        suspend(42, true, 2_000),
        root(42, "s1", Action::SessionEnd, 3_000),
    ]);
    let a = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert!(a.spans.is_suspended());
    assert_eq!(live_target(&board)["suspended"], true);
    assert_ne!(live_status(&board).0, 1);
    assert!(board.apply(suspend(42, false, 4_000)));
    assert!(!board.agents().next().unwrap().spans.is_suspended());
    assert_ne!(live_status(&board).0, 1);
    board.apply(Event {
        at: T + 500_000,
        kind: EventKind::Tick,
    });
    let runs = board.take_settled().runs;
    let fives: Vec<(i64, i64)> = runs
        .iter()
        .filter(|r| r.status == 5)
        .map(|r| (r.start, r.end))
        .collect();
    assert_eq!(fives, vec![(T + 2_000, T + 4_000)]);
}

#[test]
fn should_not_start_a_suspension_when_a_session_end_hook_arrives_for_a_running_process() {
    let board = board_of(vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
        root(42, "s1", Action::SessionEnd, 3_000),
    ]);
    let a = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert!(a.spans.suspended.is_empty());
    assert!(!a.spans.is_suspended());
}

#[test]
fn should_end_the_carried_suspension_at_death_when_the_process_dies_after_a_session_end_while_stopped()
 {
    let mut board = board_of(vec![
        detect(42, 1, 0),
        root(42, "s1", Action::RunStart, 1_000),
        suspend(42, true, 2_000),
        root(42, "s1", Action::SessionEnd, 3_000),
        Event {
            at: T + 5_000,
            kind: EventKind::ProcessDeath(key(42)),
        },
    ]);
    let a = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert!(a.spans.suspended.iter().all(|s| s.end.is_some()));
    assert_eq!(a.spans.suspended.last().unwrap().end, Some(T + 5_000));
    board.apply(Event {
        at: T + 500_000,
        kind: EventKind::Tick,
    });
    let runs = board.take_settled().runs;
    let last = runs.iter().max_by_key(|r| r.end).unwrap();
    assert_eq!((last.end, last.status), (T + 5_000, 5));
}

#[test]
fn should_not_overlap_suspended_spans_when_a_session_end_arrives_earlier_than_the_suspend() {
    let mut spans = running();
    spans.set_suspended(true, 2000);
    spans.close_session(1500);
    assert!(spans.is_suspended());
    let mut last_end = i64::MIN;
    for s in &spans.suspended {
        assert!(s.start >= last_end);
        last_end = s.end.unwrap_or(i64::MAX);
    }
    assert_eq!(
        spans.suspended.iter().filter(|s| s.end.is_none()).count(),
        1
    );
}

#[test]
fn should_carry_an_open_suspension_into_the_new_spans_when_rotating() {
    let mut spans = running();
    spans.set_suspended(true, 2000);
    let old = spans.rotate(3000);
    assert_eq!(old.suspended.last().unwrap().end, Some(3000));
    assert!(!old.is_suspended());
    assert_eq!(spans.suspended.len(), 1);
    assert_eq!(
        (spans.suspended[0].start, spans.suspended[0].end),
        (3000, None)
    );
}

#[test]
fn should_carry_nothing_when_rotating_a_span_list_that_is_not_suspended() {
    let mut spans = running();
    spans.set_suspended(true, 2000);
    spans.set_suspended(false, 2500);
    let old = spans.rotate(3000);
    assert!(spans.suspended.is_empty());
    assert_eq!(old.suspended.len(), 1);
    assert!(!old.is_suspended());
}

#[test]
fn should_report_the_underlying_status_when_suspended_over_each_status() {
    type Build = (fn(&mut Spans), u8);
    let build: Vec<Build> = vec![
        (
            |s| {
                s.apply(&plain(Action::RunStart, "", None), 1000);
            },
            1,
        ),
        (
            |s| {
                s.apply(&plain(Action::RunStart, "", None), 1000);
                s.apply(&plain(Action::RunEnd, "", None), 1500);
            },
            2,
        ),
        (
            |s| {
                s.apply(&plain(Action::AttentionRaise, "", Some("c")), 1000);
            },
            3,
        ),
        (
            |s| {
                s.apply(&plain(Action::RunStart, "", None), 1000);
                s.apply(&plain(Action::RunLimited, "", None), 1500);
            },
            6,
        ),
    ];
    for (setup, underlying) in build {
        let mut spans = Spans::default();
        setup(&mut spans);
        assert_eq!(spans.status(), Status::from_u8(underlying));
        spans.set_suspended(true, 2000);
        assert_eq!(spans.status(), Status::Suspended);
        assert_eq!(spans.status_underlying(), Status::from_u8(underlying));
    }
}

fn shell_task(id: &str, command: &str, start: i64) -> switchboard::model::events::TaskDeclared {
    switchboard::model::events::TaskDeclared {
        key: None,
        session: "s".into(),
        id: switchboard::model::tasks::TaskId::Harness(id.into()),
        kind: switchboard::model::tasks::TaskKind::Process,
        command: Some(command.into()),
        role: None,
        start,
    }
}

fn waiting_run() -> Spans {
    let mut spans = Spans::new(true);
    spans.apply(&plain(Action::RunStart, "", None), 1000);
    spans
}

fn stop_with_shell(spans: &mut Spans, at: i64) {
    spans.apply(&plain(Action::RunEnd, "", None), at);
    spans
        .tasks
        .snapshot(&[shell_task("b1", "cargo test", at)], at);
}

#[test]
fn should_show_waiting_when_the_root_stops_with_a_running_background_shell() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    assert_eq!(spans.status(), Status::Waiting);
    assert_eq!(spans.explain().deciding.unwrap().kind, "waiting task");
}

#[test]
fn should_show_idle_when_the_root_stops_without_background_work() {
    let mut spans = waiting_run();
    spans.apply(&plain(Action::RunEnd, "", None), 2000);
    assert_eq!(spans.status(), Status::Idle);
    assert!(spans.tasks.tasks().is_empty());
}

#[test]
fn should_show_working_when_the_wake_up_turn_starts_after_a_background_stop() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    spans.apply(&plain(Action::RunStart, "", None), 3000);
    assert_eq!(spans.status(), Status::Working);
    spans.apply(&plain(Action::RunEnd, "", None), 4000);
    spans.tasks.snapshot(&[], 4000);
    assert_eq!(spans.status(), Status::Idle);
    assert_eq!(
        statuses(&mut spans, Some(5000)),
        vec![
            (0, Some(1000), 0),
            (1000, Some(2000), 1),
            (2000, Some(3000), 7),
            (3000, Some(4000), 1),
            (4000, Some(5000), 2)
        ]
    );
}

#[test]
fn should_show_idle_when_a_later_stop_reports_no_background_work() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    spans.apply(&plain(Action::RunEnd, "", None), 3000);
    spans.tasks.snapshot(&[], 3000);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_keep_one_task_when_repeated_stops_list_the_same_shell() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    spans.apply(&plain(Action::RunStart, "", None), 3000);
    stop_with_shell(&mut spans, 4000);
    stop_with_shell(&mut spans, 5000);
    assert_eq!(
        spans
            .tasks
            .tasks()
            .iter()
            .filter(|t| t.end.is_none())
            .count(),
        1
    );
    assert_eq!(spans.status(), Status::Waiting);
}

#[test]
fn should_show_working_when_a_root_tool_resumes_after_a_background_stop() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    let tool = Hook {
        tool: Some("Bash".into()),
        ..plain(Action::ToolStart, "", Some("call"))
    };
    spans.apply(&tool, 3000);
    assert_eq!(spans.status(), Status::Working);
    assert_eq!(
        spans
            .tasks
            .tasks()
            .iter()
            .filter(|t| t.end.is_none())
            .count(),
        1
    );
}

#[test]
fn should_ignore_a_child_stop_when_the_root_is_in_a_turn() {
    let mut spans = waiting_run();
    spans.apply(&plain(Action::RunEnd, "child", None), 2000);
    assert!(spans.tasks.tasks().is_empty());
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_end_the_task_when_the_session_closes() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    spans.close(3000);
    assert!(
        spans
            .tasks
            .tasks()
            .iter()
            .all(|t| t.end == Some((3000, switchboard::model::tasks::EndReason::OwnerGone)))
    );
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_keep_waiting_when_the_run_fails_while_a_shell_is_listed() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    spans.apply(&plain(Action::RunStart, "", None), 2500);
    spans.apply(&plain(Action::RunFailed, "", None), 3000);
    assert_eq!(spans.status(), Status::Waiting);
}

#[test]
fn should_keep_waiting_when_a_pane_claims_idle_during_background_work() {
    let mut spans = waiting_run();
    stop_with_shell(&mut spans, 2000);
    spans.set_claim("herdr", Some(Status::Idle), 2500);
    assert_eq!(spans.status(), Status::Waiting);
}

#[test]
fn should_show_idle_when_the_harness_does_not_wake_and_a_shell_is_listed() {
    let mut spans = running();
    stop_with_shell(&mut spans, 2000);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_stay_unknown_when_a_task_is_listed_before_any_hook() {
    let mut spans = Spans::new(true);
    spans
        .tasks
        .snapshot(&[shell_task("b1", "cargo test", 500)], 500);
    assert_eq!(spans.status(), Status::Unknown);
}
