#![cfg(unix)]
use rustix::process::{Pid, Signal, kill_process};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use switchboard::sys::ProcState;
use switchboard::{
    Harness, Process,
    process::{ProcessKey, suspended, suspensions},
};

fn process(pid: i32, state: ProcState) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn key(pid: i32) -> ProcessKey {
    process(pid, ProcState::Sleeping).process_key()
}

fn watching(pids: &[i32]) -> HashSet<ProcessKey> {
    pids.iter().map(|p| key(*p)).collect()
}

#[test]
fn should_treat_t_as_suspended_and_t_as_not_when_classifying_process_states() {
    assert!(suspended(ProcState::from_char('T').unwrap()));
    assert!(!suspended(ProcState::from_char('t').unwrap()));
    for state in [ProcState::Running, ProcState::Sleeping, ProcState::Waiting] {
        assert!(!suspended(state));
    }
}

#[test]
fn should_report_a_suspend_when_a_watched_process_becomes_stopped() {
    let mut stopped = HashSet::new();
    let scan = [process(7, ProcState::Stopped)];
    assert_eq!(
        suspensions(&scan, &watching(&[7]), &mut stopped),
        vec![(key(7), true)]
    );
    assert!(stopped.contains(&key(7)));
}

#[test]
fn should_report_a_resume_when_a_stopped_process_runs_again() {
    let mut stopped = HashSet::from([key(7)]);
    let scan = [process(7, ProcState::Sleeping)];
    assert_eq!(
        suspensions(&scan, &watching(&[7]), &mut stopped),
        vec![(key(7), false)]
    );
    assert!(stopped.is_empty());
}

#[test]
fn should_report_nothing_when_the_stopped_state_is_unchanged() {
    let mut stopped = HashSet::new();
    let watched = watching(&[7, 8]);
    let scan = [
        process(7, ProcState::Stopped),
        process(8, ProcState::Running),
    ];
    suspensions(&scan, &watched, &mut stopped);
    assert!(suspensions(&scan, &watched, &mut stopped).is_empty());
}

#[test]
fn should_report_nothing_for_a_process_that_is_not_watched() {
    let mut stopped = HashSet::new();
    let scan = [process(9, ProcState::Stopped)];
    assert!(suspensions(&scan, &watching(&[7]), &mut stopped).is_empty());
    assert!(stopped.is_empty());
}

#[test]
fn should_keep_the_last_state_when_a_watched_process_is_missing_from_the_scan() {
    let mut stopped = HashSet::from([key(7)]);
    assert!(suspensions(&[], &watching(&[7]), &mut stopped).is_empty());
    assert!(stopped.contains(&key(7)));
}

#[test]
fn should_report_a_resume_on_the_first_scan_when_a_restored_suspended_process_is_running() {
    let mut stopped = HashSet::from([key(7)]);
    let scan = [process(7, ProcState::Running)];
    assert_eq!(
        suspensions(&scan, &watching(&[7]), &mut stopped),
        vec![(key(7), false)]
    );
}

fn state_of(pid: i32) -> ProcState {
    switchboard::sys::stat(pid).unwrap().unwrap().state
}

fn wait_for(pid: i32, want: bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if suspended(state_of(pid)) == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn should_read_a_real_stopped_process_as_suspended_when_sent_sigstop() {
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let raw = child.id() as i32;
    let pid = Pid::from_raw(raw).unwrap();
    kill_process(pid, Signal::STOP).unwrap();
    let stopped = wait_for(raw, true);
    kill_process(pid, Signal::CONT).unwrap();
    let resumed = wait_for(raw, false);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(stopped);
    assert!(resumed);
}
