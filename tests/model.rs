use switchboard::model::location::Location;
use switchboard::model::status::Status;
use switchboard::{
    Harness, Switchboard,
    model::events::{Action, Event, EventKind, Hook},
    model::spans::Spans,
    process::{Process, ProcessKey},
};

fn process(pid: i32, starttime: u64) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Running,
        starttime,
        boot: 1,
        parent: None,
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
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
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
    assert_eq!(
        board.agents().last().unwrap().spans.status(),
        Status::Unknown
    );
}

#[test]
fn writer_and_call_owned_attention() {
    let mut spans = Spans::default();
    assert!(spans.apply(&hook("child", Action::AttentionRaise, Some("a")), 10));
    assert!(!spans.apply(&hook("root", Action::AttentionClear, Some("a")), 20));
    assert!(!spans.apply(&hook("child", Action::AttentionClear, Some("b")), 20));
    assert!(!spans.apply(&hook("child", Action::AttentionClear, None), 30));
    assert_eq!(spans.status(), Status::Permission);
    assert!(spans.apply(&hook("child", Action::AttentionClear, Some("a")), 40));
    assert_eq!(spans.status(), Status::Unknown);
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
    h.key = Some(key.into());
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
    assert_eq!(a.spans.status(), Status::Unknown);
    assert_eq!(a.previous[0].1.activity[0].end, Some(20));
}

#[test]
fn parallel_calls_and_same_millisecond_close() {
    let mut spans = Spans::default();
    assert!(spans.apply(&hook("root", Action::AttentionRaise, Some("a")), 20));
    assert!(spans.apply(&hook("root", Action::AttentionRaise, Some("b")), 10));
    assert!(spans.apply(&hook("root", Action::AttentionClear, Some("a")), 20));
    assert_eq!(spans.status(), Status::Permission);
    assert!(!spans.apply(&hook("root", Action::AttentionRaise, Some("a")), 20));
    assert!(spans.apply(&hook("root", Action::AttentionClear, Some("b")), 25));
    assert_eq!(spans.status(), Status::Unknown);
}

#[test]
fn inferred_child_expiry_keeps_observed_attention() {
    use switchboard::model::events::ChildObservation;
    let mut spans = Spans::default();
    spans.observe(ChildObservation {
        key: ProcessKey {
            pid: 42,
            starttime: 1,
            boot: 1,
        }
        .into(),
        session: "s".into(),
        id: "child".into(),
        label: "test".into(),
        start: 10,
        last_activity: 20,
        end: None,
        blocking: false,
        in_flight: false,
        kind: switchboard::model::events::ChildKind::Plain,
    });
    spans.apply(&hook("child", Action::AttentionRaise, Some("call")), 30);
    spans.expire(200_000);
    assert_eq!(spans.status(), Status::Permission);
    let mut placeholder = Spans::default();
    placeholder.apply(&hook("missing", Action::AttentionRaise, None), 30);
    placeholder.expire(200_000);
    assert_eq!(placeholder.status(), Status::Unknown);
}

fn tool(writer: &str, action: Action, call: Option<&str>, name: &str) -> Hook {
    Hook {
        tool: Some(name.into()),
        hint: false,
        ..hook(writer, action, call)
    }
}

#[test]
fn should_clear_permission_when_the_adopted_call_completes() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1);
    assert!(!spans.apply(&tool("", Action::ToolStart, Some("x"), "Bash"), 10));
    assert!(spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12));
    assert_eq!(spans.status(), Status::Permission);
    assert!(spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 30));
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_clear_a_bash_permission_red_when_its_post_tool_use_arrives() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1);
    spans.apply(&tool("", Action::ToolStart, Some("bash1"), "Bash"), 10);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12);
    assert_eq!(spans.status(), Status::Permission);
    assert!(spans.apply(&tool("", Action::AttentionClear, Some("bash1"), "Bash"), 30));
    assert_ne!(spans.status(), Status::Permission);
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
    assert_eq!(spans.status(), Status::Permission);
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
    assert_eq!(spans.status(), Status::Permission);
}

#[test]
fn should_not_adopt_a_call_that_already_completed() {
    let mut spans = Spans::default();
    spans.apply(&tool("", Action::ToolStart, Some("x"), "Bash"), 10);
    spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 11);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12);
    assert!(!spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 20));
    assert_eq!(spans.status(), Status::Permission);
}

#[test]
fn should_clear_a_denied_permission_when_the_run_stops() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1);
    spans.apply(&tool("", Action::ToolStart, Some("x"), "Bash"), 10);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 12);
    assert!(spans.apply(&hook("", Action::RunEnd, None), 40));
    assert_eq!(spans.status(), Status::Idle);
    spans.apply(&hook("", Action::RunStart, None), 50);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 52);
    assert!(!spans.apply(&tool("", Action::AttentionClear, Some("x"), "Bash"), 60));
    assert_eq!(spans.status(), Status::Permission);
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
    assert!(spans.apply(&tool("", Action::AttentionClear, Some("968"), "Bash"), 2002));
}

#[test]
fn should_give_two_parallel_bash_prompts_their_own_spans_and_clear_each_by_its_own_id() {
    let mut spans = Spans::default();
    spans.apply(&tool("", Action::ToolStart, Some("a"), "Bash"), 1);
    spans.apply(&tool("", Action::ToolStart, Some("b"), "Bash"), 2);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 3);
    spans.apply(&tool("", Action::AttentionRaise, None, "Bash"), 4);
    assert_eq!(spans.status(), Status::Permission);
    assert!(spans.apply(&tool("", Action::AttentionClear, Some("a"), "Bash"), 5));
    assert_eq!(spans.status(), Status::Permission);
    let correlations: Vec<_> = spans
        .attention
        .iter()
        .map(|s| s.correlation.as_deref())
        .collect();
    assert_eq!(correlations, vec![Some("a"), Some("b")]);
    let open: Vec<_> = spans
        .attention
        .iter()
        .filter(|s| s.end.is_none())
        .map(|s| s.correlation.as_deref())
        .collect();
    assert_eq!(open, vec![Some("b")]);
    spans.apply(&tool("", Action::AttentionClear, Some("b"), "Bash"), 6);
    assert_ne!(spans.status(), Status::Permission);
}

#[test]
fn should_idle_after_interrupt_when_codex_turn_is_cancelled() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1);
    assert_eq!(spans.status(), Status::Working);
    assert!(spans.apply(&hook("", Action::RunEnd, None), 5));
    assert_eq!(spans.status(), Status::Idle);
}

fn on(tty: i32, workspace: i64, x: i64, col: u64) -> (Location, switchboard::model::events::Place) {
    (
        Location::Tty(tty),
        switchboard::model::events::Place {
            workspace,
            x,
            y: 0,
            tab: 0,
            col,
            row: 0,
        },
    )
}

fn order_of(
    places: Vec<(Location, switchboard::model::events::Place)>,
    agents: &[(i32, i32)],
) -> Vec<i32> {
    let mut board = Switchboard::new();
    for (n, (pid, tty)) in agents.iter().enumerate() {
        let p = Process {
            tty: *tty,
            ..process(*pid, 100)
        };
        board.apply(Event {
            at: n as i64,
            kind: EventKind::ProcessDetect(p),
        });
    }
    board.apply(Event {
        at: 100,
        kind: EventKind::Placement(places.into_iter().collect()),
    });
    switchboard::model::live::LiveView::new(&board, 1, 100)
        .targets
        .iter()
        .map(|t| t.key.process().unwrap().pid)
        .collect()
}

#[test]
fn should_order_by_workspace_when_sessions_are_placed() {
    let order = order_of(
        vec![on(1, 3, 0, 0), on(2, 1, 0, 0), on(3, 2, 0, 0)],
        &[(10, 1), (20, 2), (30, 3)],
    );
    assert_eq!(order, [20, 30, 10]);
}

#[test]
fn should_order_by_window_then_pane_when_sharing_a_workspace() {
    let order = order_of(
        vec![on(1, 1, 500, 0), on(2, 1, 0, 70), on(3, 1, 0, 0)],
        &[(10, 1), (20, 2), (30, 3)],
    );
    assert_eq!(order, [30, 20, 10]);
}

#[test]
fn should_put_special_workspaces_after_regular_ones() {
    let order = order_of(vec![on(1, -98, 0, 0), on(2, 9, 0, 0)], &[(10, 1), (20, 2)]);
    assert_eq!(order, [20, 10]);
}

#[test]
fn should_publish_the_hidden_workspace_number_unchanged_when_a_session_is_in_the_scratchpad() {
    let mut board = Switchboard::new();
    for (pid, tty) in [(10, 1), (20, 2)] {
        board.apply(Event {
            at: pid as i64,
            kind: EventKind::ProcessDetect(Process {
                tty,
                ..process(pid, 100)
            }),
        });
    }
    board.apply(Event {
        at: 100,
        kind: EventKind::Placement([on(1, -99, 0, 0), on(2, 4, 0, 0)].into_iter().collect()),
    });
    let view = switchboard::model::live::LiveView::new(&board, 1, 100);
    assert!(switchboard::model::live::hidden(
        &view.targets[1].place.unwrap()
    ));
    assert!(!switchboard::model::live::hidden(
        &view.targets[0].place.unwrap()
    ));
    let json = view.json();
    assert_eq!(json["targets"][0]["workspace"], 4);
    assert_eq!(json["targets"][1]["workspace"], -99);
}

#[test]
fn should_put_unplaced_sessions_last_in_discovery_order() {
    let order = order_of(vec![on(3, -98, 0, 0)], &[(10, 1), (20, 2), (30, 3)]);
    assert_eq!(order, [30, 10, 20]);
}

#[test]
fn should_report_no_change_when_placement_repeats() {
    let mut board = Switchboard::new();
    let places: std::collections::HashMap<_, _> = [on(1, 1, 0, 0)].into_iter().collect();
    assert!(board.apply(Event {
        at: 1,
        kind: EventKind::Placement(places.clone())
    }));
    assert!(!board.apply(Event {
        at: 2,
        kind: EventKind::Placement(places)
    }));
}

#[test]
fn should_reorder_when_a_window_moves_workspace() {
    let mut board = Switchboard::new();
    for (pid, tty) in [(10, 1), (20, 2)] {
        board.apply(Event {
            at: pid as i64,
            kind: EventKind::ProcessDetect(Process {
                tty,
                ..process(pid, 100)
            }),
        });
    }
    let first: std::collections::HashMap<_, _> =
        [on(1, 1, 0, 0), on(2, 2, 0, 0)].into_iter().collect();
    board.apply(Event {
        at: 50,
        kind: EventKind::Placement(first),
    });
    let moved: std::collections::HashMap<_, _> =
        [on(1, 3, 0, 0), on(2, 2, 0, 0)].into_iter().collect();
    assert!(board.apply(Event {
        at: 60,
        kind: EventKind::Placement(moved)
    }));
    let pids: Vec<_> = switchboard::model::live::LiveView::new(&board, 1, 60)
        .targets
        .iter()
        .map(|t| t.key.process().unwrap().pid)
        .collect();
    assert_eq!(pids, [20, 10]);
}

fn bound_board() -> (Switchboard, ProcessKey) {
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
    h.key = Some(key.into());
    board.apply(Event {
        at: 10,
        kind: EventKind::Hook(h),
    });
    (board, key)
}

#[test]
fn should_rotate_the_session_when_a_prompt_arrives_under_a_new_id_after_the_bound_time() {
    let (mut board, key) = bound_board();
    let mut h = hook("", Action::RunStart, None);
    h.key = Some(key.into());
    h.session = "new".into();
    assert!(board.apply(Event {
        at: 20,
        kind: EventKind::Hook(h)
    }));
    let a = board.agents().next().unwrap();
    assert_eq!(a.session.as_deref(), Some("new"));
    assert_eq!(a.previous[0].1.activity[0].end, Some(20));
}

#[test]
fn should_ignore_a_prompt_under_an_id_older_than_the_binding() {
    let (mut board, key) = bound_board();
    let mut h = hook("", Action::RunStart, None);
    h.key = Some(key.into());
    h.session = "old".into();
    assert!(!board.apply(Event {
        at: 5,
        kind: EventKind::Hook(h)
    }));
    let a = board.agents().next().unwrap();
    assert_eq!(a.session.as_deref(), Some("session"));
}

#[test]
fn should_still_reject_a_tool_event_under_a_foreign_id() {
    let (mut board, key) = bound_board();
    let mut h = tool("", Action::ToolStart, Some("c1"), "Bash");
    h.key = Some(key.into());
    h.session = "new".into();
    assert!(!board.apply(Event {
        at: 20,
        kind: EventKind::Hook(h)
    }));
    let a = board.agents().next().unwrap();
    assert_eq!(a.session.as_deref(), Some("session"));
}

#[test]
fn should_delegate_while_a_blocking_child_runs() {
    use switchboard::model::events::ChildObservation;
    let child = |id: &str, blocking: bool, end: Option<i64>| ChildObservation {
        key: ProcessKey {
            pid: 42,
            starttime: 1,
            boot: 1,
        }
        .into(),
        session: "s".into(),
        id: id.into(),
        label: "scout".into(),
        start: 20,
        last_activity: end.unwrap_or(20),
        end,
        blocking,
        in_flight: false,
        kind: switchboard::model::events::ChildKind::Plain,
    };
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 10);
    spans.observe(child("loose", false, None));
    assert_eq!(spans.status(), Status::Working);
    spans.observe(child("call/1#0", true, None));
    assert_eq!(spans.status(), Status::Delegating);
    assert_eq!(spans.live_children(), 2);
    spans.observe(child("call/1#0", true, Some(30)));
    assert_eq!(spans.status(), Status::Working);
}
