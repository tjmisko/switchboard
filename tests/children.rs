use switchboard::{
    children::{self, Closed},
    log::Log,
    events::{Action, ChildObservation, Event, EventKind, Hook},
    Harness, Process, Switchboard,
};

const EXPIRY: i64 = 120_000;

fn observation(id: &str, start: i64, last_activity: i64, end: Option<i64>) -> ChildObservation {
    let p = process();
    ChildObservation {
        key: p.process_key(),
        session: "session".into(),
        id: id.into(),
        label: "workflow-subagent".into(),
        start,
        last_activity,
        end,
    }
}

fn process() -> Process {
    Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: procfs::process::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    }
}

fn hook(session: &str, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(process().process_key()),
            session: session.into(),
            writer: "".into(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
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
    }
}

fn observe(board: &mut Switchboard, id: &str, start: i64, last: i64, end: Option<i64>) {
    board.apply(Event {
        at: 3,
        kind: EventKind::ChildObserved(observation(id, start, last, end)),
    });
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-children-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn should_write_a_child_once_with_end_at_last_activity_plus_expiry_when_it_expires() {
    let mut board = board();
    observe(&mut board, "a", 1_000, 5_000, None);
    board.apply(Event { at: 5_000 + EXPIRY, kind: EventKind::Tick });
    board.apply(Event { at: 5_000 + 2 * EXPIRY, kind: EventKind::Tick });
    let closed = board.take_closed();
    assert_eq!(closed, vec![child("a", 1_000, 5_000 + EXPIRY)]);
    assert!(board.take_closed().is_empty());
    let dir = temp("expire");
    children::append(&dir, &closed).unwrap();
    let text = std::fs::read_to_string(dir.join(format!("{}.jsonl", children::day_of(1_000)))).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 1);
    let value: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(value["session"], "session");
    assert_eq!(value["id"], "a");
    assert_eq!(value["label"], "workflow-subagent");
    assert_eq!(value["start"], 1_000);
    assert_eq!(value["end"], 5_000 + EXPIRY);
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
        vec![child("a", 1_000, 5_000 + EXPIRY), child("b", 2_000, 9_000 + EXPIRY)]
    );
}

#[tokio::test]
async fn should_write_nothing_when_the_log_is_replayed_at_startup() {
    let dir = temp("replay");
    let (mut log, _) = Log::recover(&dir).unwrap();
    let events = [
        Event { at: 1, kind: EventKind::ProcessDetect(process()) },
        hook("session", Action::RunStart, 2),
        Event { at: 3, kind: EventKind::ChildObserved(observation("a", 1_000, 5_000, None)) },
        Event { at: 5_000 + EXPIRY, kind: EventKind::Tick },
    ];
    log.append(&events).unwrap();
    drop(log);
    let (log, board) = Log::recover(&dir).unwrap();
    let agent = board.agents().next().unwrap();
    assert!(agent.spans.activity.iter().any(|s| s.writer == "a" && s.end.is_some()));
    let (events, inbox) = tokio::sync::mpsc::channel(8);
    let (views, _live) = tokio::sync::watch::channel(Default::default());
    let (_queries, query_inbox) = tokio::sync::mpsc::channel(1);
    let (history, written) = std::sync::mpsc::channel();
    events.send(Event::now(EventKind::Tick)).await.unwrap();
    drop(events);
    switchboard::ingest::run(log, board, inbox, views, query_inbox, Default::default(), history)
        .await
        .unwrap();
    assert!(written.try_recv().is_err());
}

fn history(board: &Switchboard, generated_at: i64) -> switchboard::view::History {
    switchboard::view::History {
        version: 1,
        generated_at,
        agents: board.agents().cloned().collect(),
        usage: Vec::new(),
        activity: Vec::new(),
    }
}

fn lane_board(at: i64) -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event { at, kind: EventKind::ProcessDetect(process()) });
    board.apply(hook("session", Action::RunStart, at + 1));
    board
}

fn day(name: &str) -> switchboard::view::Window {
    switchboard::view::Window::local(name).unwrap()
}

fn draw(
    board: &Switchboard,
    window: &switchboard::view::Window,
    dir: &std::path::Path,
    now: i64,
) -> serde_json::Value {
    let finished = children::read(dir, window.start, window.end);
    switchboard::view::envelope_with(history(board, now), window, &finished)
}

#[test]
fn should_draw_a_reopened_child_as_one_bar_spanning_both_when_it_closes_again() {
    let window = day("2026-11-05");
    let dir = temp("reopen");
    let t = window.start;
    children::append(&dir, &[child("a", t + 1_000, t + 2_000), child("a", t + 5_000, t + 9_000)]).unwrap();
    let data = draw(&lane_board(t), &window, &dir, t + 10_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["activity"], serde_json::json!([[1_000, 8_000]]));
}

#[test]
fn should_draw_a_child_on_both_days_when_it_crosses_midnight() {
    let first = day("2026-11-05");
    let second = day("2026-11-06");
    let dir = temp("midnight");
    children::append(&dir, &[child("a", first.end - 1_000, first.end + 2_000)]).unwrap();
    let one = draw(&lane_board(first.start), &first, &dir, first.end);
    assert_eq!(one["lanes"][0]["children"][0]["activity"], serde_json::json!([[first.end - first.start - 1_000, 1_000]]));
    let two = draw(&lane_board(second.start), &second, &dir, second.start + 10_000);
    assert_eq!(two["lanes"][0]["children"][0]["activity"], serde_json::json!([[0, 2_000]]));
}

#[test]
fn should_draw_children_of_a_live_session_when_they_finished_hours_ago() {
    let window = day("2026-11-06");
    let dir = temp("hours");
    let t = window.start;
    let hour = 3_600_000;
    children::append(&dir, &[child("a", t + hour, t + hour + 60_000)]).unwrap();
    let data = draw(&lane_board(t), &window, &dir, t + 6 * hour);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["id"], "a");
    assert_eq!(kids[0]["activity"], serde_json::json!([[hour, 60_000]]));
}

#[test]
fn should_draw_a_running_child_from_memory_when_it_has_no_record_on_disk() {
    let window = day("2026-11-06");
    let dir = temp("running");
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
    let dir = temp("memory-wins");
    let t = window.start;
    children::append(&dir, &[child("a", t + 1_000, t + 2_000)]).unwrap();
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
    let dir = temp("closed-both");
    let t = window.start;
    children::append(&dir, &[child("a", t + 1_000, t + 2_000)]).unwrap();
    let mut board = lane_board(t);
    observe(&mut board, "a", t + 1_000, t + 2_000, Some(t + 2_000));
    let data = draw(&board, &window, &dir, t + 6_000);
    let kids = data["lanes"][0]["children"].as_array().unwrap();
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0]["activity"], serde_json::json!([[1_000, 1_000]]));
}

#[test]
fn should_skip_corrupt_and_truncated_lines_when_reading_the_day_file() {
    let window = day("2026-11-06");
    let dir = temp("corrupt");
    let t = window.start;
    children::append(&dir, &[child("a", t + 1_000, t + 2_000)]).unwrap();
    let path = dir.join(format!("{}.jsonl", children::day_of(t + 1_000)));
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("not json\n{\"session\":\"session\",\"id\":\"b\",\"label\":\"x\",\"start\":");
    text.push('\n');
    text.push_str("{\"session\":\"session\",\"id\":\"c\"\n");
    std::fs::write(&path, text).unwrap();
    children::append(&dir, &[child("d", t + 3_000, t + 4_000)]).unwrap();
    let data = draw(&lane_board(t), &window, &dir, t + 10_000);
    let ids: Vec<_> = data["lanes"][0]["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kid| kid["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, vec!["a", "d"]);
}

#[test]
fn should_return_lanes_without_children_when_the_day_has_no_child_file() {
    let window = day("2026-11-06");
    let dir = temp("missing").join("absent");
    let data = draw(&lane_board(window.start), &window, &dir, window.start + 10_000);
    assert_eq!(data["lanes"].as_array().unwrap().len(), 1);
    assert!(data["lanes"][0]["children"].as_array().unwrap().is_empty());
}
