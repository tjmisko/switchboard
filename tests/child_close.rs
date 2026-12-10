use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
    model::spans::Spans,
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

fn artifact_end(spans: &Spans, id: &str) -> Option<i64> {
    spans
        .activity
        .iter()
        .find(|s| s.writer == id && s.correlation.as_deref() == Some("artifact"))
        .expect("artifact span")
        .end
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

#[test]
fn should_close_an_open_child_span_at_its_expiry_when_the_parent_closes_long_after() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.close(10_000_000);
    assert_eq!(artifact_end(&spans, "a"), Some(5_000 + EXPIRY));
}

#[test]
fn should_close_an_open_child_span_at_the_parent_close_when_that_comes_before_expiry() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.close(6_000);
    assert_eq!(artifact_end(&spans, "a"), Some(6_000));
}

#[test]
fn should_close_the_root_span_at_the_parent_close_when_children_are_present() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.activity.push(switchboard::model::spans::Span {
        start: 2_000,
        end: None,
        writer: "".into(),
        correlation: None,
        user_input: false,
    });
    spans.close(10_000_000);
    let root = spans.activity.iter().find(|s| s.writer.is_empty()).unwrap();
    assert_eq!(root.end, Some(10_000_000));
}

#[test]
fn should_not_reopen_an_expired_child_span_when_the_same_unfinished_observation_repeats() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.expire(5_000 + EXPIRY);
    spans.expire(5_000 + 2 * EXPIRY);
    assert!(!spans.children.contains_key("a"));
    spans.observe(observation("a", 1_000, 5_000, None));
    assert_eq!(artifact_end(&spans, "a"), Some(5_000 + EXPIRY));
}

#[test]
fn should_not_reopen_a_finished_child_span_when_a_stale_unfinished_observation_repeats() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, Some(5_000)));
    spans.expire(5_000 + EXPIRY);
    spans.observe(observation("a", 1_000, 5_000, None));
    assert_eq!(artifact_end(&spans, "a"), Some(5_000));
}

#[test]
fn should_reopen_an_expired_child_span_when_the_child_shows_activity_after_its_close() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.expire(5_000 + EXPIRY);
    spans.observe(observation("a", 1_000, 5_000 + EXPIRY + 1, None));
    assert_eq!(artifact_end(&spans, "a"), None);
}

#[test]
fn should_keep_each_child_end_when_a_restart_re_observes_children_just_before_session_rollover() {
    let mut board = board();
    let rescan = 10_000_000;
    let ids = [
        ("a", 1_000, 5_000),
        ("b", 6_000, 9_000),
        ("c", 10_000, 20_000),
    ];
    for (id, start, last) in ids {
        board.apply(Event {
            at: 3,
            kind: EventKind::ChildObserved(observation(id, start, last, None)),
        });
    }
    board.apply(Event {
        at: rescan - 1_000,
        kind: EventKind::Tick,
    });
    for (id, start, last) in ids {
        board.apply(Event {
            at: rescan,
            kind: EventKind::ChildObserved(observation(id, start, last, None)),
        });
    }
    board.apply(hook("next", Action::SessionStart, rescan + 13_000));
    let agent = board.agents().next().unwrap();
    let (_, old) = agent.previous.last().expect("archived episode");
    for (id, _, last) in ids {
        assert_eq!(artifact_end(old, id), Some(last + EXPIRY), "{id}");
    }
}

#[test]
fn should_close_open_children_at_their_expiry_when_the_session_ends() {
    let mut board = board();
    board.apply(Event {
        at: 3,
        kind: EventKind::ChildObserved(observation("a", 1_000, 5_000, None)),
    });
    board.apply(hook("session", Action::SessionEnd, 10_000_000));
    let agent = board.agents().next().unwrap();
    assert_eq!(artifact_end(&agent.spans, "a"), Some(5_000 + EXPIRY));
}

fn child_tool_start(id: &str) -> Hook {
    Hook {
        key: Some(process().process_key().into()),
        session: "session".into(),
        writer: id.into(),
        correlation: Some("call".into()),
        action: Action::ToolStart,
        user_input: false,
        label: None,
        tool: Some("Bash".into()),
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

#[test]
fn should_keep_a_child_live_while_its_tool_call_is_open_past_the_quiet_cap() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.apply(&child_tool_start("a"), 5_000);
    spans.expire(5_000 + 10 * 60_000);
    assert_eq!(artifact_end(&spans, "a"), None);
    assert!(spans.children.contains_key("a"));
}

#[test]
fn should_expire_a_child_with_no_open_call_after_two_minutes() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.expire(5_000 + EXPIRY);
    assert_eq!(artifact_end(&spans, "a"), Some(5_000 + EXPIRY));
}

#[test]
fn should_expire_a_child_whose_open_call_is_older_than_thirty_minutes() {
    let mut spans = Spans::default();
    spans.observe(observation("a", 1_000, 5_000, None));
    spans.apply(&child_tool_start("a"), 5_000);
    spans.expire(5_000 + 30 * 60_000);
    assert_eq!(artifact_end(&spans, "a"), Some(5_000 + EXPIRY));
}
