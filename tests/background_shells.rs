mod common;

use switchboard::model::events::{
    Action, ChildObservation, Descendant, Event, EventKind, Hook, TreeDiff,
};
use switchboard::model::status::Status;
use switchboard::model::tasks::ProcessOrigin;
use switchboard::{Harness, Process, Switchboard, process::ProcessKey};

const AGENT: i32 = 42;

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 1,
        boot: 1,
    }
}

fn board(harness: Harness) -> Switchboard {
    common::default_config();
    let mut board = Switchboard::new();
    board.apply(Event {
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
    });
    board
}

fn hook(action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key(AGENT).into()),
            session: "s".into(),
            writer: String::new(),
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

fn started(pid: i32, command: &str, at: i64, listening: bool) -> Event {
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

fn ended(pid: i32, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::ProcessTreeObserved(TreeDiff {
            harness: key(AGENT),
            full: false,
            more: false,
            started: vec![],
            ended: vec![key(pid)],
            listening: vec![],
        }),
    }
}

fn status(board: &Switchboard) -> Status {
    board.agents().next().unwrap().spans.status()
}

fn waiting() -> Switchboard {
    let mut board = board(Harness::Claude);
    board.apply(hook(Action::RunStart, 10));
    board.apply(started(50, "cargo test", 15, false));
    board.apply(hook(Action::RunEnd, 20));
    board
}

#[test]
fn should_stay_waiting_when_the_background_shell_is_still_alive() {
    let board = waiting();
    assert_eq!(status(&board), Status::Waiting);
}

#[test]
fn should_show_idle_when_the_background_shell_exits() {
    let mut board = waiting();
    board.apply(ended(50, 40));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_show_idle_when_no_shell_outlived_the_stop() {
    let mut board = board(Harness::Claude);
    board.apply(hook(Action::RunStart, 10));
    board.apply(started(50, "cargo test", 15, false));
    board.apply(ended(50, 18));
    board.apply(hook(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_stay_delegating_when_a_child_agent_still_runs_after_the_shell_ends() {
    let mut board = board(Harness::Claude);
    board.apply(hook(Action::RunStart, 10));
    board.apply(started(50, "cargo test", 12, false));
    board.apply(Event {
        at: 15,
        kind: EventKind::ChildObserved(ChildObservation {
            key: key(AGENT).into(),
            session: "s".into(),
            id: "agent".into(),
            label: "agent".into(),
            start: 15,
            last_activity: 15,
            end: None,
            blocking: false,
            in_flight: false,
            kind: switchboard::model::events::ChildKind::Plain,
        }),
    });
    board.apply(hook(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Delegating);
    board.apply(ended(50, 30));
    assert_eq!(status(&board), Status::Delegating);
}

#[test]
fn should_show_waiting_again_when_a_new_shell_starts_in_a_later_turn_and_ends() {
    let mut board = waiting();
    board.apply(ended(50, 40));
    assert_eq!(status(&board), Status::Idle);
    board.apply(hook(Action::RunStart, 50));
    board.apply(started(51, "make test", 55, false));
    board.apply(hook(Action::RunEnd, 60));
    assert_eq!(status(&board), Status::Waiting);
    board.apply(ended(51, 80));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_show_idle_when_the_harness_does_not_wake_and_a_shell_outlives_the_stop() {
    let mut board = board(Harness::Codex);
    board.apply(hook(Action::RunStart, 10));
    board.apply(started(50, "cargo test", 15, false));
    board.apply(hook(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_show_idle_and_list_a_service_when_the_shell_listens() {
    let mut board = board(Harness::Claude);
    board.apply(hook(Action::RunStart, 10));
    board.apply(started(50, "python3 -m http.server", 15, true));
    board.apply(hook(Action::RunEnd, 20));
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.spans.status(), Status::Idle);
    assert!(agent.spans.waiting_on().is_empty());
    let services = agent.spans.services();
    assert_eq!(services.len(), 1);
    assert_eq!(
        services[0].command.as_deref(),
        Some("python3 -m http.server")
    );
}

#[test]
fn should_name_what_the_session_waits_on_when_it_is_waiting() {
    let board = waiting();
    let agent = board.agents().next().unwrap();
    let held = agent.spans.waiting_on();
    assert_eq!(held.len(), 1);
    assert_eq!(
        (held[0].kind, held[0].command.as_deref()),
        ("process", Some("cargo test"))
    );
}

#[test]
fn should_show_working_when_a_prompt_arrives_while_a_shell_runs() {
    let mut board = waiting();
    board.apply(hook(Action::RunStart, 30));
    assert_eq!(status(&board), Status::Working);
    board.apply(hook(Action::RunEnd, 35));
    assert_eq!(status(&board), Status::Waiting);
}
