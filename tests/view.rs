use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, Event, EventKind, Hook},
    view::{History, Window, envelope},
};

#[test]
fn maintained_projection_clips_midnight_and_preserves_open_tails() {
    let mut board = Switchboard::new();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    };
    let key = p.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    let event = |at, action| Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key.into()),
            session: "s".into(),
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
    };
    board.apply(event(10, Action::RunStart));
    board.apply(event(20, Action::RunEnd));
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    let spans = &board.agents().next().unwrap().spans;
    assert_eq!(spans.settled.len(), 2);
    assert_eq!(spans.hot.len(), 1);
    let window = Window {
        day: "test".into(),
        start: 15,
        end: 30,
    };
    let data = envelope(
        History {
            version: 1,
            generated_at: 20,
            agents: board.agents().cloned().collect(),
            usage: Vec::new(),
            activity: Vec::new(),
            focus: Vec::new(),
        },
        &window,
    );
    assert_eq!(data["lanes"][0]["start"], 0);
    assert_eq!(
        data["lanes"][0]["segments"],
        serde_json::json!([[5, 1], [null, 2]])
    );
    assert_eq!(data["summary"]["by_status"]["1"], 5);
    assert!(data["totals"]["cost_usd"].is_null());
}

#[test]
fn local_windows_reject_bad_dates() {
    assert!(Window::local("2026-11-05").is_some());
    assert!(Window::local("2026-02-30").is_none());
    assert!(Window::local("2026-11-05&other=1").is_none());
}

fn window(start: i64, end: i64) -> Window {
    Window {
        day: "test".into(),
        start,
        end,
    }
}

fn suspended_lane(window: Window, early_suspend: bool) -> serde_json::Value {
    let mut board = Switchboard::new();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    };
    let key = p.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    let hook = |at, action| Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key.into()),
            session: "s".into(),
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
    };
    let suspend = |at, suspended| Event {
        at,
        kind: EventKind::ProcessSuspend { key, suspended },
    };
    if early_suspend {
        board.apply(suspend(5, true));
        board.apply(suspend(8, false));
    }
    board.apply(hook(10, Action::RunStart));
    board.apply(suspend(20, true));
    board.apply(suspend(40, false));
    board.apply(hook(50, Action::RunEnd));
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    envelope(
        History {
            version: 1,
            generated_at: 60,
            agents: board.agents().cloned().collect(),
            usage: Vec::new(),
            activity: Vec::new(),
            focus: Vec::new(),
        },
        &window,
    )
}

#[test]
fn should_send_before_when_a_lane_opens_suspended_in_the_window() {
    let data = suspended_lane(window(30, 45), false);
    assert_eq!(
        data["lanes"][0]["segments"],
        serde_json::json!([[10, 5], [5, 1]])
    );
    assert_eq!(data["lanes"][0]["before"], 1);
}

#[test]
fn should_omit_before_when_the_lane_does_not_open_suspended() {
    let data = suspended_lane(window(5, 45), false);
    assert!(data["lanes"][0].get("before").is_none());
}

#[test]
fn should_omit_before_when_suspension_follows_unknown_status() {
    let data = suspended_lane(window(6, 45), true);
    assert!(data["lanes"][0].get("before").is_none());
    assert_eq!(data["lanes"][0]["segments"][0][1], 5);
}

#[test]
fn should_count_suspended_time_under_status_5_when_before_is_sent() {
    let data = suspended_lane(window(30, 45), false);
    assert_eq!(data["summary"]["by_status"]["5"], 10);
}

#[test]
fn should_label_a_history_ghost_with_its_source_when_the_stored_harness_is_external() {
    let mut stored = switchboard::stored::Stored::default();
    for (pid, harness) in [(1, "aider"), (2, "claude"), (3, "bogus Name")] {
        stored.agents.push(switchboard::settled::AgentRow {
            key: switchboard::process::ProcessKey {
                pid,
                starttime: 1,
                boot: 1,
            }
            .into(),
            harness: harness.into(),
            project: "p".into(),
            title: "t".into(),
            session: Some("s".into()),
            observed_at: 10,
            ended_at: None,
            cwd: None,
            parent: None,
        });
        stored.runs.push(switchboard::settled::RunRow {
            key: switchboard::process::ProcessKey {
                pid,
                starttime: 1,
                boot: 1,
            }
            .into(),
            session: "s".into(),
            start: 10,
            end: 20,
            status: 1,
        });
    }
    let history = History {
        version: 1,
        generated_at: 20,
        agents: Vec::new(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let data = switchboard::view::envelope_stored(history, &window(0, 30), &stored);
    let agent = |pid: i64| {
        data["lanes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["pid"] == pid)
            .map(|l| l["agent"].clone())
    };
    assert_eq!(agent(1), Some("aider".into()));
    assert_eq!(agent(2), Some("claude".into()));
    assert_eq!(agent(3), Some("claude".into()));
}

fn waiting_board() -> Switchboard {
    use switchboard::model::events::TaskDeclared;
    use switchboard::model::tasks::{TaskId, TaskKind};
    let mut board = Switchboard::new();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    };
    let key = p.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    let hook = |at, action| Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key.into()),
            session: "s".into(),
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
    };
    let task = |id: &str, kind, command: Option<&str>, at| Event {
        at,
        kind: EventKind::TaskStarted(TaskDeclared {
            key: None,
            session: "s".into(),
            id: TaskId::Harness(id.into()),
            kind,
            command: command.map(str::to_owned),
            role: None,
            start: at,
        }),
    };
    board.apply(hook(10, Action::RunStart));
    board.apply(task("b1", TaskKind::Process, Some("cargo test"), 12));
    board.apply(task("dev", TaskKind::Process, Some("npm run dev"), 13));
    board.apply(task("a1", TaskKind::Agent, None, 14));
    board.apply(hook(20, Action::RunEnd));
    let ended = |id: &str, at| Event {
        at,
        kind: EventKind::TaskEnded {
            key: None,
            session: "s".into(),
            id: TaskId::Harness(id.into()),
            reason: switchboard::model::tasks::EndReason::Exited,
        },
    };
    board.apply(ended("a1", 25));
    board.apply(ended("b1", 40));
    board
}

fn timeline(board: &Switchboard, window: Window) -> serde_json::Value {
    envelope(
        History {
            version: 1,
            generated_at: 50,
            agents: board.agents().cloned().collect(),
            usage: Vec::new(),
            activity: Vec::new(),
            focus: Vec::new(),
        },
        &window,
    )
}

#[test]
fn should_list_each_task_with_kind_command_role_and_open_end_when_the_lane_is_serialized() {
    let board = waiting_board();
    let data = timeline(&board, window(0, 100));
    assert_eq!(
        data["lanes"][0]["tasks"],
        serde_json::json!([
            [12, 28, "process", "cargo test", "work", true],
            [13, null, "process", "npm run dev", "service", true],
            [14, 11, "agent", null, "work", true],
        ])
    );
}

#[test]
fn should_clip_task_offsets_to_the_window_when_a_task_started_before_it() {
    let board = waiting_board();
    let data = timeline(&board, window(30, 100));
    assert_eq!(
        data["lanes"][0]["tasks"],
        serde_json::json!([
            [0, 10, "process", "cargo test", "work", true],
            [0, null, "process", "npm run dev", "service", true],
        ])
    );
}

#[test]
fn should_leave_out_tasks_that_ended_before_the_window_when_the_lane_is_serialized() {
    let board = waiting_board();
    let data = timeline(&board, window(45, 100));
    let tasks = data["lanes"][0]["tasks"].as_array().unwrap();
    assert!(tasks.iter().all(|task| task[3] != "cargo test"));
}

#[test]
fn should_count_waiting_time_under_status_seven_when_a_work_task_is_open() {
    let board = waiting_board();
    let data = timeline(&board, window(0, 100));
    assert_eq!(
        data["lanes"][0]["segments"],
        serde_json::json!([[9, 0], [10, 1], [5, 4], [15, 7], [null, 2]])
    );
    assert_eq!(data["summary"]["by_status"]["7"], 15);
}

#[test]
fn should_count_scheduled_time_under_status_eight_when_only_a_timer_is_open() {
    use switchboard::model::events::TaskDeclared;
    use switchboard::model::tasks::{EndReason, TaskId, TaskKind};
    let mut board = waiting_board();
    board.apply(Event {
        at: 45,
        kind: EventKind::TaskStarted(TaskDeclared {
            key: None,
            session: "s".into(),
            id: TaskId::Harness("t".into()),
            kind: TaskKind::Timer,
            command: Some("wake".into()),
            role: None,
            start: 45,
        }),
    });
    board.apply(Event {
        at: 48,
        kind: EventKind::TaskEnded {
            key: None,
            session: "s".into(),
            id: TaskId::Harness("t".into()),
            reason: EndReason::Exited,
        },
    });
    let data = timeline(&board, window(0, 100));
    assert_eq!(
        data["lanes"][0]["segments"],
        serde_json::json!([[9, 0], [10, 1], [5, 4], [15, 7], [5, 2], [3, 8], [null, 2]])
    );
    assert_eq!(data["summary"]["by_status"]["8"], 3);
    assert_eq!(data["summary"]["by_status"]["7"], 15);
}
