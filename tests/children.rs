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

#[test]
fn should_write_nothing_when_the_log_is_replayed_at_startup() {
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
    let (_, mut board) = Log::recover(&dir).unwrap();
    assert!(board.take_closed().is_empty());
    let agent = board.agents().next().unwrap();
    assert!(agent.spans.activity.iter().any(|s| s.writer == "a" && s.end.is_some()));
}
