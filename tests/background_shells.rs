#![cfg(target_os = "linux")]
mod common;

use common::Tool;
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use switchboard::model::live::LiveView;
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
    process::{self, ProcessKey},
    sys,
};

fn me() -> ProcessKey {
    process::key_for_pid(std::process::id() as i32).unwrap()
}

fn board() -> Switchboard {
    common::default_config();
    let key = me();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid: key.pid,
            ppid: 1,
            tty: 1,
            harness: Harness::Claude,
            cwd: None,
            state: sys::ProcState::Sleeping,
            starttime: key.starttime,
            boot: key.boot,
            parent: None,
        }),
    });
    board
}

fn hook(action: Action, background: bool, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(me().into()),
            session: "s".into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            background: if background { switchboard::model::events::Background::Firm } else { Default::default() },
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn status(board: &Switchboard) -> Status {
    board.agents().find(|a| a.key() == me().into()).unwrap().spans.status()
}

fn waiting() -> Switchboard {
    let mut board = board();
    board.apply(hook(Action::RunStart, false, 10));
    board.apply(hook(Action::RunEnd, true, 20));
    assert_eq!(status(&board), Status::Delegating);
    board
}

fn shell(tool: &Tool) -> Child {
    let child = Command::new(&tool.bin)
        .args(["-c", "read line"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    common::wait_for_comm(child.id() as i32, &tool.comm);
    child
}

fn poll(board: &mut Switchboard, tool: &Tool, sent: &mut HashMap<ProcessKey, i64>, at: i64) -> usize {
    let view = LiveView::new(board, 1, at);
    let parents = process::shell_parents(&sys::processes(), |s| s.comm == tool.comm);
    let gone = process::shells_gone(&view.targets, &parents, sent);
    for key in &gone {
        board.apply(Event { at, kind: EventKind::ShellsGone(*key) });
    }
    gone.len()
}

#[test]
fn should_stay_delegating_when_the_background_shell_is_still_alive() {
    let tool = Tool::sh();
    let mut child = shell(&tool);
    let mut board = waiting();
    let mut sent = HashMap::new();
    assert_eq!(poll(&mut board, &tool, &mut sent, 30), 0);
    assert_eq!(status(&board), Status::Delegating);
    drop(child.stdin.take());
    child.wait().unwrap();
}

#[test]
fn should_show_idle_on_the_next_poll_when_the_background_shell_exits() {
    let tool = Tool::sh();
    let mut child = shell(&tool);
    let mut board = waiting();
    let mut sent = HashMap::new();
    assert_eq!(poll(&mut board, &tool, &mut sent, 30), 0);
    drop(child.stdin.take());
    child.wait().unwrap();
    assert_eq!(poll(&mut board, &tool, &mut sent, 40), 1);
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_show_idle_when_no_shell_was_running_at_the_stop() {
    let tool = Tool::sh();
    let mut board = waiting();
    let mut sent = HashMap::new();
    assert_eq!(poll(&mut board, &tool, &mut sent, 30), 1);
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_send_once_and_stay_delegating_when_a_child_agent_still_runs_after_the_shells_are_gone() {
    let tool = Tool::sh();
    let mut board = board();
    board.apply(hook(Action::RunStart, false, 10));
    board.apply(Event {
        at: 15,
        kind: EventKind::ChildObserved(ChildObservation {
            key: me().into(),
            session: "s".into(),
            id: "agent".into(),
            label: "agent".into(),
            start: 15,
            last_activity: 15,
            end: None, blocking: false, in_flight: false,
        }),
    });
    board.apply(hook(Action::RunEnd, true, 20));
    let mut sent = HashMap::new();
    assert_eq!(poll(&mut board, &tool, &mut sent, 30), 1);
    assert_eq!(status(&board), Status::Delegating);
    assert_eq!(poll(&mut board, &tool, &mut sent, 40), 0);
}

#[test]
fn should_send_again_when_a_new_shell_starts_and_exits_while_still_delegating() {
    let tool = Tool::sh();
    let mut board = waiting();
    let mut sent = HashMap::new();
    let mut first = shell(&tool);
    assert_eq!(poll(&mut board, &tool, &mut sent, 30), 0);
    drop(first.stdin.take());
    first.wait().unwrap();
    assert_eq!(poll(&mut board, &tool, &mut sent, 40), 1);
    board.apply(hook(Action::RunStart, false, 50));
    let mut second = shell(&tool);
    board.apply(hook(Action::RunEnd, true, 60));
    assert_eq!(poll(&mut board, &tool, &mut sent, 70), 0);
    assert_eq!(status(&board), Status::Delegating);
    drop(second.stdin.take());
    second.wait().unwrap();
    assert_eq!(poll(&mut board, &tool, &mut sent, 80), 1);
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_not_count_a_zombie_shell_when_finding_shell_parents() {
    let tool = Tool::sh();
    let mut child = shell(&tool);
    let pid = child.id() as i32;
    drop(child.stdin.take());
    common::within(std::time::Duration::from_secs(5), || {
        sys::stat(pid).ok().flatten().is_some_and(|s| s.state == sys::ProcState::Zombie)
    });
    let parents = process::shell_parents(&sys::processes(), |s| s.comm == tool.comm);
    assert!(!parents.contains(&(std::process::id() as i32)));
    child.wait().unwrap();
}

#[test]
fn should_treat_only_shells_as_background_work_when_matching_comm() {
    for comm in ["bash", "sh", "zsh", "dash", "fish", "ksh"] {
        assert!(process::is_shell(comm), "{comm}");
    }
    for comm in ["node", "python3", "rust-analyzer", "claude", "", "bash ", "Bash"] {
        assert!(!process::is_shell(comm), "{comm}");
    }
}
