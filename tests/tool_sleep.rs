// Tool::sleep stands in for a renamed agent process; these pin the properties callers rely on.
#![cfg(target_os = "linux")]

use std::time::{Duration, Instant};

mod common;
use common::{Pty, Tool, within};

fn comm(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn state(pid: i32) -> Option<char> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(") ")?.1.chars().next()
}

fn children(pid: i32) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default()
}

#[test]
fn should_keep_the_tool_name_and_pid_with_no_children_while_sleeping() {
    let tool = Tool::sleep();
    let pty = Pty::spawn(&tool, &["300"], &[]);
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(500) {
        assert_eq!(comm(pty.pid), tool.comm);
        assert_eq!(children(pty.pid).trim(), "");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn should_stop_continue_and_die_on_signals_when_sleeping_on_a_pty() {
    let tool = Tool::sleep();
    let mut pty = Pty::spawn(&tool, &["300"], &[]);
    pty.signal(rustix::process::Signal::STOP);
    within(Duration::from_secs(5), || state(pty.pid) == Some('T'));
    pty.signal(rustix::process::Signal::CONT);
    within(Duration::from_secs(5), || state(pty.pid) == Some('S'));
    assert_eq!(comm(pty.pid), tool.comm);
    pty.finish();
    assert_eq!(state(pty.pid), None);
}

#[test]
fn should_keep_the_tool_name_and_exit_after_the_duration_when_run_without_a_tty() {
    let tool = Tool::sleep();
    let mut child = tool.setsid(&["0.3"]);
    let pid = child.id() as i32;
    assert_eq!(comm(pid), tool.comm);
    let status = child.wait().unwrap();
    assert!(status.success());
}
