mod common;

use serde_json::json;
use switchboard::model::events::{
    Action, ChildObservation, Descendant, Event, EventKind, Hook, TaskDeclared, TreeDiff,
};
use switchboard::model::live::LiveView;
use switchboard::model::status::Status;
use switchboard::model::tasks::ProcessOrigin;
use switchboard::model::tasks::{EndReason, Role, TASK_EXPIRE_MS, TaskId, TaskKind};
use switchboard::{Harness, Process, Switchboard, journal, process::ProcessKey, wire};

const AGENT: i32 = 42;

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 1,
        boot: 1,
    }
}

fn board_for(harness: Harness) -> Switchboard {
    common::default_config();
    let mut board = Switchboard::new();
    board.apply(detect(harness));
    board
}

fn detect(harness: Harness) -> Event {
    Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid: AGENT,
            ppid: 1,
            tty: 1,
            harness,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        }),
    }
}

fn board() -> Switchboard {
    board_for(Harness::Claude)
}

fn hook_event(action: Action, writer: &str, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key(AGENT).into()),
            session: "s".into(),
            writer: writer.into(),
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

fn run(action: Action, at: i64) -> Event {
    hook_event(action, "", at)
}

fn declared(id: &str, kind: TaskKind, command: Option<&str>, at: i64) -> TaskDeclared {
    TaskDeclared {
        key: None,
        session: "s".into(),
        id: TaskId::Harness(id.into()),
        kind,
        command: command.map(str::to_owned),
        role: None,
        start: at,
    }
}

fn started(id: &str, kind: TaskKind, command: Option<&str>, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::TaskStarted(declared(id, kind, command, at)),
    }
}

fn snapshot(tasks: Vec<TaskDeclared>, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::TaskSnapshot {
            key: None,
            session: "s".into(),
            tasks,
        },
    }
}

fn process_started(pid: i32, command: &str, at: i64, listening: bool) -> Event {
    let descendant = Descendant {
        key: key(pid),
        ppid: AGENT,
        start: at,
        command: Some(command.into()),
        origin: ProcessOrigin::Tool,
        listening,
    };
    Event {
        at,
        kind: EventKind::ProcessTreeObserved(TreeDiff {
            harness: key(AGENT),
            full: false,
            more: false,
            started: vec![descendant],
            ended: vec![],
            listening: vec![],
        }),
    }
}

fn child(end: Option<i64>, in_flight: bool, blocking: bool) -> Event {
    Event {
        at: 15,
        kind: EventKind::ChildObserved(ChildObservation {
            key: key(AGENT).into(),
            session: "s".into(),
            id: "a1".into(),
            label: "worker".into(),
            start: 15,
            last_activity: end.unwrap_or(15),
            end,
            blocking,
            in_flight,
            kind: switchboard::model::events::ChildKind::Plain,
        }),
    }
}

fn status(board: &Switchboard) -> Status {
    board.agents().next().unwrap().spans.status()
}

fn ended(id: &str, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::TaskEnded {
            key: None,
            session: "s".into(),
            id: TaskId::Harness(id.into()),
            reason: EndReason::Exited,
        },
    }
}

fn timeline(board: &Switchboard) -> Vec<switchboard::model::spans::StatusSpan> {
    let mut spans = board.agents().next().unwrap().spans.clone();
    spans.project(0, None, i64::MAX);
    spans.settled.iter().chain(&spans.hot).cloned().collect()
}

fn stopped(board: &mut Switchboard) {
    board.apply(run(Action::RunStart, 10));
    board.apply(run(Action::RunEnd, 20));
}

#[test]
fn should_show_unknown_when_a_task_is_open_before_the_first_hook() {
    let mut board = board();
    board.apply(Event {
        at: 5,
        kind: EventKind::TaskSnapshot {
            key: Some(key(AGENT).into()),
            session: "s".into(),
            tasks: vec![],
        },
    });
    assert_eq!(status(&board), Status::Unknown);
}

#[test]
fn should_show_suspended_over_waiting_when_the_process_is_paused() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("b1", TaskKind::Process, Some("cargo test"), 12));
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Waiting);
    board.apply(Event {
        at: 30,
        kind: EventKind::ProcessSuspend {
            key: key(AGENT),
            suspended: true,
        },
    });
    assert_eq!(status(&board), Status::Suspended);
}

#[test]
fn should_show_limited_over_waiting_when_a_usage_limit_is_open() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("b1", TaskKind::Process, Some("cargo test"), 12));
    board.apply(run(Action::RunLimited, 20));
    assert_eq!(status(&board), Status::Limited);
}

#[test]
fn should_never_make_delegating_when_stop_lists_only_t_prefixed_agent_entries() {
    let mut board = board();
    stopped(&mut board);
    let listed: Vec<TaskDeclared> = (0..11)
        .map(|n| declared(&format!("t{n}"), TaskKind::Agent, None, 20))
        .collect();
    board.apply(snapshot(listed, 20));
    assert_eq!(status(&board), Status::Idle);
    assert_eq!(board.agents().next().unwrap().spans.tasks.tasks().len(), 11);
}

#[test]
fn should_delegate_when_a_task_notification_agent_is_declared_by_a_tool_result() {
    let mut board = board();
    stopped(&mut board);
    board.apply(started("t1", TaskKind::Agent, None, 21));
    assert_eq!(status(&board), Status::Delegating);
    board.apply(snapshot(
        vec![declared("t1", TaskKind::Agent, None, 25)],
        25,
    ));
    assert_eq!(status(&board), Status::Delegating);
    board.apply(snapshot(vec![], 30));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_keep_delegating_between_turns_when_a_child_burst_is_open() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(child(None, false, false));
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Delegating);
    board.apply(child(Some(40), false, false));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_keep_delegating_when_a_child_is_in_flight_past_the_activity_grace() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(child(None, true, false));
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Delegating);
}

#[test]
fn should_end_an_agent_task_when_the_child_with_its_id_ends() {
    let mut board = board();
    stopped(&mut board);
    board.apply(started("a1", TaskKind::Agent, None, 21));
    assert_eq!(status(&board), Status::Delegating);
    board.apply(child(Some(40), false, false));
    let ended = board
        .agents()
        .next()
        .unwrap()
        .spans
        .tasks
        .task(&TaskId::Harness("a1".into()))
        .unwrap()
        .end;
    assert_eq!(ended, Some((40, EndReason::Exited)));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_withdraw_an_agent_declared_by_agent_id_when_the_stop_lists_only_another_id() {
    let mut board = board();
    stopped(&mut board);
    board.apply(started("a1", TaskKind::Agent, None, 21));
    board.apply(snapshot(
        vec![declared("t9", TaskKind::Agent, None, 22)],
        22,
    ));
    assert_eq!(status(&board), Status::Idle);
    let tasks = board.agents().next().unwrap().spans.tasks.tasks().to_vec();
    let end = |id: &str| {
        tasks
            .iter()
            .find(|t| t.id == TaskId::Harness(id.into()))
            .unwrap()
            .end
    };
    assert_eq!(end("a1"), Some((22, EndReason::Withdrawn)));
    assert_eq!(end("t9"), None);
}

#[test]
fn should_show_delegating_when_a_blocked_lead_is_in_a_turn() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(child(None, false, true));
    assert_eq!(status(&board), Status::Delegating);
}

#[test]
fn should_show_working_when_the_lead_is_in_a_turn_and_not_blocked() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(child(None, false, false));
    assert_eq!(status(&board), Status::Working);
}

#[test]
fn should_keep_waiting_when_the_user_prompts_again_and_the_task_still_runs() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started(
        "b1",
        TaskKind::Process,
        Some("until grep -q done log; do sleep 5; done"),
        12,
    ));
    board.apply(run(Action::RunEnd, 20));
    for turn in 0..4 {
        board.apply(run(Action::RunStart, 30 + turn * 10));
        board.apply(run(Action::RunEnd, 35 + turn * 10));
        assert_eq!(status(&board), Status::Waiting, "turn {turn}");
    }
}

#[test]
fn should_show_waiting_when_a_monitor_is_declared() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    let events = switchboard::claude::tasks::parse_all(
        &json!({"session_id":"s", "tool_name":"Monitor", "tool_use_id":"c", "tool_input":{"command":"until grep -q done log; do sleep 2; done"}, "tool_response":{"backgroundTaskId":"m1"}}),
        "PostToolUse",
        Some(key(AGENT)),
        12,
    );
    for event in events {
        board.apply(event);
    }
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Waiting);
}

#[test]
fn should_show_idle_with_a_service_when_a_listening_task_outlives_the_turn() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(process_started(50, "./serve-docs", 12, true));
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Idle);
    assert_eq!(board.agents().next().unwrap().spans.services().len(), 1);
}

#[test]
fn should_become_a_task_and_not_stay_working_when_a_foreground_server_outlives_its_turn() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(process_started(50, "npm run dev", 12, false));
    assert_eq!(status(&board), Status::Working);
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Idle);
    assert_eq!(board.agents().next().unwrap().spans.tasks.tasks().len(), 1);
}

#[test]
fn should_show_waiting_when_a_work_task_is_open_and_idle_when_the_harness_cannot_wake() {
    for (harness, expect) in [
        (Harness::Claude, Status::Waiting),
        (Harness::Codex, Status::Idle),
        (Harness::Pi, Status::Idle),
    ] {
        let mut board = board_for(harness);
        board.apply(run(Action::RunStart, 10));
        board.apply(started("b1", TaskKind::Process, Some("cargo test"), 12));
        board.apply(run(Action::RunEnd, 20));
        assert_eq!(status(&board), expect, "{harness:?}");
    }
}

#[test]
fn should_show_scheduled_when_only_a_timer_is_open() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("t", TaskKind::Process, Some("sleep 600"), 12));
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Scheduled);
}

#[test]
fn should_show_waiting_when_a_work_task_and_a_timer_are_open() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("t", TaskKind::Process, Some("sleep 600"), 12));
    board.apply(started("b1", TaskKind::Process, Some("cargo test"), 13));
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Waiting);
}

#[test]
fn should_show_idle_when_only_a_service_is_open() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("s", TaskKind::Process, Some("npm run dev"), 12));
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_draw_scheduled_then_waiting_then_idle_on_the_timeline_when_tasks_come_and_go() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("t", TaskKind::Process, Some("sleep 600"), 12));
    board.apply(run(Action::RunEnd, 20));
    board.apply(started("b1", TaskKind::Process, Some("cargo test"), 30));
    board.apply(ended("b1", 40));
    board.apply(ended("t", 50));
    let runs: Vec<(i64, Status)> = timeline(&board)
        .into_iter()
        .filter(|run| run.start >= 10)
        .map(|run| (run.start, run.status))
        .collect();
    assert_eq!(
        runs,
        [
            (10, Status::Working),
            (20, Status::Scheduled),
            (30, Status::Waiting),
            (40, Status::Scheduled),
            (50, Status::Idle)
        ]
    );
}

#[test]
fn should_bind_and_withdraw_a_shell_on_the_stop_id_when_it_equals_the_background_task_id() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("bg1", TaskKind::Process, Some("cargo test"), 12));
    board.apply(run(Action::RunEnd, 20));
    board.apply(snapshot(
        vec![declared("bg1", TaskKind::Process, Some("cargo test"), 20)],
        20,
    ));
    assert_eq!(board.agents().next().unwrap().spans.tasks.tasks().len(), 1);
    assert_eq!(status(&board), Status::Waiting);
    board.apply(snapshot(vec![], 30));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_expire_a_task_without_a_pid_after_two_hours_when_nothing_ends_it() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("b1", TaskKind::Process, Some("cargo test"), 12));
    board.apply(run(Action::RunEnd, 20));
    board.apply(Event {
        at: 11 + TASK_EXPIRE_MS,
        kind: EventKind::Tick,
    });
    assert_eq!(status(&board), Status::Waiting);
    board.apply(Event {
        at: 12 + TASK_EXPIRE_MS + 1,
        kind: EventKind::Tick,
    });
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_show_waiting_in_the_live_view_with_what_it_waits_on() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(started("b1", TaskKind::Process, Some("cargo test"), 12));
    board.apply(run(Action::RunEnd, 20));
    let view = LiveView::new(&board, 1, 100).json();
    assert_eq!(view["v"], 2);
    let row = &view["targets"][0];
    assert_eq!(row["status_name"], "waiting");
    assert_eq!(row["status"], 7);
    assert_eq!(
        row["waiting_on"],
        json!([{"kind":"process", "command":"cargo test", "since":12}])
    );
    assert_eq!(row["services"], json!([]));
}

#[test]
fn should_list_a_timer_without_a_command_in_the_live_view_when_the_cron_has_no_text() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(run(Action::RunEnd, 20));
    board.apply(snapshot(
        vec![declared("cron_c1", TaskKind::Timer, None, 21)],
        21,
    ));
    let view = LiveView::new(&board, 1, 100).json();
    assert_eq!(
        view["targets"][0]["waiting_on"],
        json!([{"kind":"timer", "since":21}])
    );
}

#[test]
fn should_keep_the_declared_role_apart_from_the_override_when_a_monitor_declares_service() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    let mut monitor = declared("m1", TaskKind::Process, Some("tail -f log"), 12);
    monitor.role = Some(Role::Service);
    board.apply(Event {
        at: 12,
        kind: EventKind::TaskStarted(monitor),
    });
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Idle);
}

fn old_stop_bytes(tag: u8) -> Vec<u8> {
    let mut bytes = wire::encode(&run(Action::RunEnd, 20)).unwrap();
    bytes.extend([8, 1, 0, tag]);
    bytes
}

#[test]
fn should_replay_old_records_as_idle_when_a_stop_carries_a_background_tag_and_a_shells_gone_follows()
 {
    let mut gone = wire::encode(&Event {
        at: 25,
        kind: EventKind::ProcessDeath(key(AGENT)),
    })
    .unwrap();
    gone[1] = 13;
    let events = vec![
        detect(Harness::Claude),
        run(Action::RunStart, 10),
        wire::decode(&old_stop_bytes(2)).unwrap(),
        wire::decode(&gone).unwrap(),
    ];
    let board = journal::replay(events);
    assert_eq!(status(&board), Status::Idle);
}
