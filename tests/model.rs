use switchboard::{
    Harness, Switchboard,
    events::{Action, Event, EventKind, Hook},
    process::{Process, ProcessKey},
    spans::Spans,
};

fn process(pid: i32, starttime: u64) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: procfs::process::ProcState::Running,
        starttime,
        boot: 1,
    }
}

fn hook(writer: &str, action: Action, correlation: Option<&str>) -> Hook {
    Hook {
        key: None,
        session: "session".into(),
        writer: writer.into(),
        correlation: correlation.map(str::to_owned),
        action,
        user_input: false,
        label: None,
        tool: None,
    }
}

#[test]
fn duplicate_lifecycle_and_pid_reuse() {
    let mut board = Switchboard::new();
    let p = process(42, 1);
    let key = p.process_key();
    let detect = Event {
        at: 10,
        kind: EventKind::ProcessDetect(p),
    };
    assert!(board.apply(detect.clone()));
    assert!(!board.apply(detect));
    let death = Event {
        at: 20,
        kind: EventKind::ProcessDeath(key),
    };
    assert!(board.apply(death.clone()));
    assert!(!board.apply(death));
    assert!(board.apply(Event {
        at: 30,
        kind: EventKind::ProcessDetect(process(42, 2))
    }));
    assert_eq!(board.agents().count(), 2);
    assert_eq!(board.agents().next().unwrap().ended_at, Some(20));
    assert_eq!(board.agents().last().unwrap().spans.status(), 0);
}

#[test]
fn writer_and_call_owned_attention() {
    let mut spans = Spans::default();
    assert!(spans.apply(&hook("child", Action::AttentionRaise, Some("a")), 10));
    assert!(!spans.apply(&hook("root", Action::AttentionClear, Some("a")), 20));
    assert!(!spans.apply(&hook("child", Action::AttentionClear, Some("b")), 20));
    assert!(!spans.apply(&hook("child", Action::AttentionClear, None), 30));
    assert_eq!(spans.status(), 3);
    assert!(spans.apply(&hook("child", Action::AttentionClear, Some("a")), 40));
    assert_eq!(spans.status(), 0);
    assert!(!spans.apply(&hook("child", Action::AttentionRaise, Some("a")), 10));
}

#[test]
fn rotation_rejects_old_session_and_keeps_spans() {
    let mut board = Switchboard::new();
    let key = ProcessKey {
        pid: 42,
        starttime: 1,
        boot: 1,
    };
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process(42, 1)),
    });
    let mut h = hook("", Action::RunStart, None);
    h.key = Some(key);
    assert!(board.apply(Event {
        at: 10,
        kind: EventKind::Hook(h.clone())
    }));
    let mut rotate = h.clone();
    rotate.session = "new".into();
    rotate.action = Action::SessionStart;
    assert!(board.apply(Event {
        at: 20,
        kind: EventKind::Hook(rotate)
    }));
    h.action = Action::RunEnd;
    assert!(!board.apply(Event {
        at: 30,
        kind: EventKind::Hook(h)
    }));
    let a = board.agents().next().unwrap();
    assert_eq!(a.spans.status(), 0);
    assert_eq!(a.previous[0].1.activity[0].end, Some(20));
}

#[test]
fn parallel_calls_and_same_millisecond_close() {
    let mut spans = Spans::default();
    assert!(spans.apply(&hook("root", Action::AttentionRaise, Some("a")), 20));
    assert!(spans.apply(&hook("root", Action::AttentionRaise, Some("b")), 10));
    assert!(spans.apply(&hook("root", Action::AttentionClear, Some("a")), 20));
    assert_eq!(spans.status(), 3);
    assert!(!spans.apply(&hook("root", Action::AttentionRaise, Some("a")), 20));
    assert!(spans.apply(&hook("root", Action::AttentionClear, Some("b")), 25));
    assert_eq!(spans.status(), 0);
}

#[test]
fn usage_revisions_replace_across_process_lifetimes() {
    use switchboard::events::Usage;
    let mut board = Switchboard::new();
    let mut report = Usage {
        at: 10,
        key: ProcessKey {
            pid: 42,
            starttime: 1,
            boot: 1,
        },
        session: "s".into(),
        message: "m".into(),
        model: "test".into(),
        tokens: [10, 2, 0, 0],
        cost_micros: None,
    };
    assert!(board.apply(Event {
        at: 20,
        kind: EventKind::Usage(report.clone())
    }));
    assert!(!board.apply(Event {
        at: 21,
        kind: EventKind::Usage(report.clone())
    }));
    report.key.pid = 43;
    report.tokens[1] = 5;
    assert!(board.apply(Event {
        at: 22,
        kind: EventKind::Usage(report.clone())
    }));
    report.tokens[1] = 3;
    assert!(!board.apply(Event {
        at: 19,
        kind: EventKind::Usage(report)
    }));
    assert_eq!(board.usage().count(), 1);
    assert_eq!(board.usage().next().unwrap().tokens, [10, 5, 0, 0]);
}

#[test]
fn inferred_child_expiry_keeps_observed_attention() {
    use switchboard::events::ChildObservation;
    let mut spans = Spans::default();
    spans.observe(ChildObservation {
        key: ProcessKey {
            pid: 42,
            starttime: 1,
            boot: 1,
        },
        session: "s".into(),
        id: "child".into(),
        label: "test".into(),
        start: 10,
        last_activity: 20,
        end: None,
    });
    spans.apply(&hook("child", Action::AttentionRaise, Some("call")), 30);
    spans.expire(200_000);
    assert_eq!(spans.status(), 3);
    let mut placeholder = Spans::default();
    placeholder.apply(&hook("missing", Action::AttentionRaise, None), 30);
    placeholder.expire(200_000);
    assert_eq!(placeholder.status(), 0);
}

fn tool(writer: &str, action: Action, call: Option<&str>, name: &str) -> Hook {
    Hook {
        tool: Some(name.into()),
        ..hook(writer, action, call)
    }
}

#[test]
fn should_clear_permission_when_the_adopted_call_completes() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1);
    assert!(!spans.apply(&tool("", Action::ToolStart, Some("x"), "Bash"), 10));
    assert!(spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12));
    assert_eq!(spans.status(), 3);
    assert!(spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 30));
    assert_eq!(spans.status(), 1);
}

#[test]
fn should_keep_permission_when_a_sibling_call_completes() {
    let mut spans = Spans::default();
    spans.apply(&tool("", Action::ToolStart, Some("x"), "Bash"), 10);
    spans.apply(&tool("", Action::ToolStart, Some("y"), "view_image"), 11);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12);
    assert!(!spans.apply(
        &tool("", Action::AttentionClear, Some("y"), "view_image"),
        20
    ));
    assert_eq!(spans.status(), 3);
}

#[test]
fn should_not_adopt_a_call_from_another_writer() {
    let mut spans = Spans::default();
    spans.apply(&tool("child", Action::ToolStart, Some("x"), "Bash"), 10);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12);
    assert!(!spans.apply(
        &tool("child", Action::AttentionClear, Some("x"), "Bash"),
        20
    ));
    assert_eq!(spans.status(), 3);
}

#[test]
fn should_not_adopt_a_call_that_already_completed() {
    let mut spans = Spans::default();
    spans.apply(&tool("", Action::ToolStart, Some("x"), "Bash"), 10);
    spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 11);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12);
    assert!(!spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 20));
    assert_eq!(spans.status(), 3);
}

#[test]
fn should_clear_a_denied_permission_when_the_run_stops() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1);
    spans.apply(&tool("", Action::ToolStart, Some("x"), "Bash"), 10);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12);
    assert!(spans.apply(&hook("", Action::RunEnd, None), 40));
    assert_eq!(spans.status(), 2);
    spans.apply(&hook("", Action::RunStart, None), 50);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 52);
    assert!(!spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 60));
    assert_eq!(spans.status(), 3);
}

#[test]
fn should_bound_pending_calls_when_tools_never_complete() {
    let mut spans = Spans::default();
    for n in 0..1000 {
        spans.apply(
            &tool("", Action::ToolStart, Some(&n.to_string()), "Bash"),
            n,
        );
    }
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 2000);
    assert!(!spans.apply(&tool("", Action::AttentionClear, Some("0"), "Bash"), 2001));
    assert!(spans.apply(&tool("", Action::AttentionClear, Some("999"), "Bash"), 2002));
}

#[test]
fn should_idle_after_interrupt_when_codex_turn_is_cancelled() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1);
    assert_eq!(spans.status(), 1);
    assert!(spans.apply(&hook("", Action::RunEnd, None), 5));
    assert_eq!(spans.status(), 2);
}
