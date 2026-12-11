#![cfg(feature = "history")]
mod common;

use switchboard::{
    Harness, Process, Switchboard,
    children::Closed,
    history, journal,
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
};

const EXPIRY: i64 = 120_000;

fn observation(id: &str, start: i64, last_activity: i64, end: Option<i64>) -> ChildObservation {
    let p = process();
    ChildObservation {
        key: p.process_key().into(),
        session: "session".into(),
        id: id.into(),
        label: "workflow-subagent".into(),
        start,
        last_activity,
        end,
        blocking: false,
        in_flight: false,
        kind: switchboard::model::events::ChildKind::Plain,
    }
}

fn process() -> Process {
    Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn hook(session: &str, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(process().process_key().into()),
            session: session.into(),
            writer: "".into(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn board() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process()),
    });
    board.apply(hook("session", Action::RunStart, 2));
    board
}

fn child(id: &str, start: i64, end: i64) -> Closed {
    Closed {
        session: "session".into(),
        id: id.into(),
        label: "workflow-subagent".into(),
        start,
        end,
        suspect: false,
        kind: switchboard::model::events::ChildKind::Plain,
    }
}

fn observe(board: &mut Switchboard, id: &str, start: i64, last: i64, end: Option<i64>) {
    board.apply(Event {
        at: 3,
        kind: EventKind::ChildObserved(observation(id, start, last, end)),
    });
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = common::scratch(format!(
        "switchboard-children-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn should_write_a_child_once_with_end_at_last_activity_plus_expiry_when_it_expires() {
    let mut board = board();
    observe(&mut board, "a", 1_000, 5_000, None);
    board.apply(Event {
        at: 5_000 + EXPIRY,
        kind: EventKind::Tick,
    });
    board.apply(Event {
        at: 5_000 + 2 * EXPIRY,
        kind: EventKind::Tick,
    });
    let closed = board.take_closed();
    assert_eq!(closed, vec![child("a", 1_000, 5_000 + EXPIRY)]);
    assert!(board.take_closed().is_empty());
}

#[test]
fn should_write_a_child_with_the_observed_end_when_the_observation_carries_one() {
    let mut board = board();
    observe(&mut board, "a", 1_000, 5_000, Some(4_000));
    assert_eq!(board.take_closed(), vec![child("a", 1_000, 4_000)]);
}

#[test]
fn should_write_a_child_again_when_a_later_observation_extends_its_end() {
    let mut board = board();
    observe(&mut board, "a", 1_000, 5_000, Some(4_000));
    assert_eq!(board.take_closed(), vec![child("a", 1_000, 4_000)]);
    observe(&mut board, "a", 1_000, 6_000, Some(7_000));
    assert_eq!(board.take_closed(), vec![child("a", 1_000, 7_000)]);
}

#[test]
fn should_write_open_children_at_their_own_expiry_when_the_parent_session_rolls_over() {
    let mut board = board();
    observe(&mut board, "a", 1_000, 5_000, None);
    observe(&mut board, "b", 2_000, 9_000, None);
    board.apply(hook("next", Action::SessionStart, 10_000_000));
    let mut closed = board.take_closed();
    closed.sort_by(|x, y| x.id.cmp(&y.id));
    assert_eq!(
        closed,
        vec![
            child("a", 1_000, 5_000 + EXPIRY),
            child("b", 2_000, 9_000 + EXPIRY)
        ]
    );
}

#[tokio::test]
async fn should_write_no_children_again_when_the_journal_is_replayed_at_startup() {
    let path = temp("replay").join("history.sqlite");
    let events = [
        Event {
            at: 1,
            kind: EventKind::ProcessDetect(process()),
        },
        hook("session", Action::RunStart, 2),
        Event {
            at: 3,
            kind: EventKind::ChildObserved(observation("a", 1_000, 5_000, None)),
        },
        Event {
            at: 5_000 + EXPIRY,
            kind: EventKind::Tick,
        },
    ];
    let mut running = Switchboard::new();
    let mut entries = Vec::new();
    for event in events {
        entries.push((running.owner(&event), event.clone()));
        running.apply(event);
    }
    let mut conn = history::open(&path).unwrap();
    journal::write(&mut conn, &entries).unwrap();
    let board = journal::replay(journal::read_live(&conn).unwrap());
    let agent = board.agents().next().unwrap();
    assert!(
        agent
            .spans
            .activity
            .iter()
            .any(|s| s.writer == "a" && s.end.is_some())
    );
    let (events, inbox) = tokio::sync::mpsc::channel(8);
    let (views, _live) = tokio::sync::watch::channel(Default::default());
    let (_queries, query_inbox) = tokio::sync::mpsc::channel(1);
    let (history, written) = std::sync::mpsc::channel();
    events.send(Event::now(EventKind::Tick)).await.unwrap();
    drop(events);
    switchboard::model::ingest::run(
        board,
        inbox,
        views,
        query_inbox,
        Default::default(),
        switchboard::history::History::detached(history),
        Default::default(),
    )
    .await
    .unwrap();
    while let Ok(record) = written.try_recv() {
        assert!(!matches!(record, history::Message::Closed(_)));
    }
}

fn history(board: &Switchboard, generated_at: i64) -> switchboard::view::History {
    switchboard::view::History {
        version: 1,
        generated_at,
        agents: board.agents().cloned().collect(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    }
}

fn lane_board(at: i64) -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event {
        at,
        kind: EventKind::ProcessDetect(process()),
    });
    board.apply(hook("session", Action::RunStart, at + 1));
    board
}

fn day(name: &str) -> switchboard::view::Window {
    switchboard::view::Window::local(name).unwrap()
}

fn store(name: &str, closed: &[Closed]) -> std::path::PathBuf {
    let path = temp(name).join("history.sqlite");
    let mut conn = history::open(&path).unwrap();
    history::write(&mut conn, closed).unwrap();
    path
}

fn draw(
    board: &Switchboard,
    window: &switchboard::view::Window,
    path: &std::path::Path,
    now: i64,
) -> serde_json::Value {
    let finished = history::read_file(path, window.start, window.end);
    switchboard::view::envelope_with(history(board, now), window, &finished)
}

#[test]
fn should_draw_a_resumed_child_as_two_bars_when_its_bursts_are_stored_apart() {
    let window = day("2026-11-05");
    let t = window.start;
    let dir = store(
        "reopen",
        &[
            child("a", t + 1_000, t + 2_000),
            child("a", t + 5_000, t + 9_000),
        ],
    );
    let data = draw(&lane_board(t), &window, &dir, t + 10_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(
        kids[0]["activity"],
        serde_json::json!([[1_000, 1_000], [5_000, 4_000]])
    );
}

#[test]
fn should_draw_a_child_on_both_days_when_it_crosses_midnight() {
    let first = day("2026-11-05");
    let second = day("2026-11-06");
    let dir = store(
        "midnight",
        &[child("a", first.end - 1_000, first.end + 2_000)],
    );
    let one = draw(&lane_board(first.start), &first, &dir, first.end);
    assert_eq!(
        one["lanes"][0]["children"][0]["activity"],
        serde_json::json!([[first.end - first.start - 1_000, 1_000]])
    );
    let two = draw(
        &lane_board(second.start),
        &second,
        &dir,
        second.start + 10_000,
    );
    assert_eq!(
        two["lanes"][0]["children"][0]["activity"],
        serde_json::json!([[0, 2_000]])
    );
}

#[test]
fn should_draw_children_of_a_live_session_when_they_finished_hours_ago() {
    let window = day("2026-11-06");
    let t = window.start;
    let hour = 3_600_000;
    let dir = store("hours", &[child("a", t + hour, t + hour + 60_000)]);
    let data = draw(&lane_board(t), &window, &dir, t + 6 * hour);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["id"], "a");
    assert_eq!(kids[0]["activity"], serde_json::json!([[hour, 60_000]]));
}

#[test]
fn should_draw_a_running_child_from_memory_when_it_has_no_record_on_disk() {
    let window = day("2026-11-06");
    let dir = temp("running").join("absent.sqlite");
    let t = window.start;
    let mut board = lane_board(t);
    observe(&mut board, "a", t + 1_000, t + 5_000, None);
    let data = draw(&board, &window, &dir, t + 6_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["id"], "a");
    assert!(kids[0]["activity"][0][1].is_null());
}

#[test]
fn should_prefer_memory_when_a_child_is_open_and_also_on_disk() {
    let window = day("2026-11-06");
    let t = window.start;
    let dir = store("memory-wins", &[child("a", t + 1_000, t + 2_000)]);
    let mut board = lane_board(t);
    observe(&mut board, "a", t + 1_000, t + 5_000, None);
    let data = draw(&board, &window, &dir, t + 6_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["activity"], serde_json::json!([[1_000, null]]));
}

#[test]
fn should_draw_one_bar_when_a_closed_child_is_in_memory_and_on_disk() {
    let window = day("2026-11-06");
    let t = window.start;
    let dir = store("closed-both", &[child("a", t + 1_000, t + 2_000)]);
    let mut board = lane_board(t);
    observe(&mut board, "a", t + 1_000, t + 2_000, Some(t + 2_000));
    let data = draw(&board, &window, &dir, t + 6_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["activity"], serde_json::json!([[1_000, 1_000]]));
}

#[test]
fn should_return_lanes_without_children_when_the_database_is_missing() {
    let window = day("2026-11-06");
    let dir = temp("missing").join("absent.sqlite");
    let data = draw(
        &lane_board(window.start),
        &window,
        &dir,
        window.start + 10_000,
    );
    assert_eq!(data["lanes"].as_array().unwrap().len(), 1);
    assert!(data["lanes"][0]["children"].as_array().unwrap().is_empty());
}

const THREE_HOURS: i64 = 3 * 60 * 60 * 1000;

#[test]
fn should_store_each_burst_apart_when_a_later_burst_exceeds_three_hours() {
    let mut board = board();
    observe(&mut board, "a", 1_000, 5_000, Some(1_000 + 600_000));
    let mut closed = board.take_closed();
    let later = 2_000_000;
    observe(
        &mut board,
        "a",
        later,
        later + 5_000,
        Some(later + THREE_HOURS + 1_800_000),
    );
    closed.extend(board.take_closed());
    assert!(closed.iter().all(|c| !c.suspect));
    let path = temp("union").join("history.sqlite");
    let mut conn = history::open(&path).unwrap();
    history::write(&mut conn, &closed).unwrap();
    let rows = history::read(&conn, 0, i64::MAX).unwrap();
    assert_eq!(
        rows,
        vec![
            child("a", 1_000, 601_000),
            child("a", later, later + THREE_HOURS + 1_800_000)
        ]
    );
}

fn suspect_child(id: &str, start: i64, end: i64) -> Closed {
    Closed {
        suspect: true,
        ..child(id, start, end)
    }
}

#[test]
fn should_draw_a_stored_child_as_suspect_with_a_reason_when_the_record_is_suspect() {
    let window = day("2026-11-06");
    let t = window.start;
    let dir = store(
        "stored-suspect",
        &[
            suspect_child("a", t + 1_000, t + 2_000),
            child("b", t + 1_000, t + 2_000),
        ],
    );
    let data = draw(&lane_board(t), &window, &dir, t + 6_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids[0]["suspect"], true);
    assert_eq!(
        kids[0]["suspect_reason"],
        "End time estimated from incomplete history"
    );
    assert_eq!(kids[1]["suspect"], false);
    assert!(kids[1].get("suspect_reason").is_none());
}

#[test]
fn should_clear_suspect_when_a_confirmed_stored_record_joins_a_suspect_in_memory_child() {
    let window = day("2026-11-06");
    let t = window.start;
    let dir = store("clear-suspect", &[child("a", t + 1_000, t + 2_000)]);
    let mut board = lane_board(t);
    observe(
        &mut board,
        "a",
        t + 10_000,
        t + 20_000,
        Some(t + 10_000 + THREE_HOURS + 1),
    );
    let data = draw(&board, &window, &dir, t + 6_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["activity"].as_array().unwrap().len(), 2);
    assert_eq!(kids[0]["suspect"], false);
}

#[test]
fn should_not_mark_a_stored_child_suspect_when_its_span_exceeds_three_hours() {
    let window = day("2026-11-06");
    let t = window.start;
    let dir = store(
        "overlong",
        &[
            child("a", t + 1_000, t + 1_000 + THREE_HOURS + 1),
            child("b", t + 1_000, t + 1_000 + THREE_HOURS),
            Closed {
                kind: switchboard::model::events::ChildKind::Workflow,
                ..child("wf_c", t + 1_000, t + 1_000 + 2 * THREE_HOURS)
            },
        ],
    );
    let data = draw(&lane_board(t), &window, &dir, t + 6_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    let find = |id: &str| kids.iter().find(|k| k["id"] == id).unwrap();
    assert_eq!(find("a")["suspect"], false);
    assert!(find("a").get("suspect_reason").is_none());
    assert_eq!(find("b")["suspect"], false);
    assert!(!kids.iter().any(|k| k["id"] == "wf_c"));
    assert_eq!(data["lanes"][0]["workflows"][0]["id"], "wf_c");
}

#[test]
fn should_not_mark_an_in_memory_child_suspect_when_it_ran_over_three_hours() {
    let window = day("2026-11-06");
    let t = window.start;
    let dir = temp("mem-overlong").join("absent.sqlite");
    let mut board = lane_board(t);
    observe(
        &mut board,
        "a",
        t + 10_000,
        t + 20_000,
        Some(t + 10_000 + THREE_HOURS + 1),
    );
    let data = draw(&board, &window, &dir, t + 6_000);
    let kid = &data["lanes"][0]["children"][0];
    assert_eq!(kid["suspect"], false);
    assert!(kid.get("suspect_reason").is_none());
}

fn tick(board: &mut Switchboard, at: i64) {
    board.apply(Event {
        at,
        kind: EventKind::Tick,
    });
}

#[test]
fn should_draw_a_stored_child_when_it_expired_from_memory_but_its_span_remains() {
    let window = day("2026-11-06");
    let t = window.start;
    let dir = store("expired", &[child("a", t + 1_000, t + 2_000)]);
    let mut board = lane_board(t);
    observe(&mut board, "a", t + 1_000, t + 2_000, Some(t + 2_000));
    tick(&mut board, t + 2_000 + 10 * EXPIRY);
    let data = draw(&board, &window, &dir, t + 2_000 + 10 * EXPIRY);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["id"], "a");
    assert_eq!(kids[0]["activity"], serde_json::json!([[1_000, 1_000]]));
}

#[test]
fn should_draw_every_stored_child_when_more_than_the_in_memory_cap_were_observed() {
    let window = day("2026-11-06");
    let t = window.start;
    let ids: Vec<String> = (0..200).map(|n| format!("a{n:03}")).collect();
    let closed: Vec<Closed> = ids
        .iter()
        .enumerate()
        .map(|(n, id)| child(id, t + 1_000 * n as i64, t + 1_000 * n as i64 + 500))
        .collect();
    let dir = store("cap", &closed);
    let mut board = lane_board(t);
    for (n, id) in ids.iter().enumerate() {
        let start = t + 1_000 * n as i64;
        observe(&mut board, id, start, start + 500, Some(start + 500));
    }
    let data = draw(&board, &window, &dir, t + 300_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 200);
}

fn wait(writer: &str, start: i64, end: i64) -> switchboard::settled::ClosedWait {
    switchboard::settled::ClosedWait {
        session: "session".into(),
        writer: writer.into(),
        start,
        end,
    }
}

fn tool_wait(writer: &str, start: i64, end: Option<i64>) -> Event {
    Event {
        at: start,
        kind: EventKind::ToolWaitObserved(switchboard::model::events::ToolWait {
            key: process().process_key().into(),
            session: "session".into(),
            writer: writer.into(),
            start,
            end,
        }),
    }
}

#[test]
fn should_draw_root_and_child_tool_waits_when_they_are_stored() {
    let window = day("2026-11-06");
    let t = window.start;
    let stored = switchboard::stored::Stored {
        children: vec![child("a", t + 1_000, t + 90_000)],
        tool_waits: vec![
            wait("", t + 2_000, t + 40_000),
            wait("a", t + 5_000, t + 50_000),
        ],
        ..Default::default()
    };
    let data =
        switchboard::view::envelope_stored(history(&lane_board(t), t + 100_000), &window, &stored);
    let lane = &data["lanes"][0];
    assert_eq!(lane["tool_waits"], serde_json::json!([[2_000, 38_000]]));
    assert_eq!(
        lane["children"][0]["tool_waits"],
        serde_json::json!([[5_000, 45_000]])
    );
}

#[test]
fn should_merge_live_and_stored_waits_when_they_overlap() {
    let window = day("2026-11-06");
    let t = window.start;
    let mut board = lane_board(t);
    board.apply(tool_wait("", t + 30_000, None));
    let stored = switchboard::stored::Stored {
        tool_waits: vec![wait("", t + 2_000, t + 40_000)],
        ..Default::default()
    };
    let data = switchboard::view::envelope_stored(history(&board, t + 100_000), &window, &stored);
    assert_eq!(
        data["lanes"][0]["tool_waits"],
        serde_json::json!([[2_000, null]])
    );
}

#[test]
fn should_clip_a_wait_to_the_window_when_it_crosses_midnight() {
    let window = day("2026-11-06");
    let t = window.start;
    let stored = switchboard::stored::Stored {
        tool_waits: vec![wait("", t - 10_000, t + 20_000)],
        ..Default::default()
    };
    let data =
        switchboard::view::envelope_stored(history(&lane_board(t), t + 100_000), &window, &stored);
    assert_eq!(
        data["lanes"][0]["tool_waits"],
        serde_json::json!([[0, 20_000]])
    );
}

#[test]
fn should_draw_no_waits_when_none_belong_to_the_lane() {
    let window = day("2026-11-06");
    let t = window.start;
    let stored = switchboard::stored::Stored {
        tool_waits: vec![switchboard::settled::ClosedWait {
            session: "other".into(),
            ..wait("", t + 2_000, t + 40_000)
        }],
        ..Default::default()
    };
    let data =
        switchboard::view::envelope_stored(history(&lane_board(t), t + 100_000), &window, &stored);
    assert_eq!(data["lanes"][0]["tool_waits"], serde_json::json!([]));
}
