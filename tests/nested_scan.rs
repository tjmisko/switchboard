mod common;

use switchboard::Harness;
use switchboard::process::{Process, ProcessKey, Verdicts, scan_harnesses_in};
use switchboard::sys::{ProcState, Stat};

const TTY: i32 = 34816;

fn stat(pid: i32, ppid: i32, tty: i32, comm: &str) -> Stat {
    Stat {
        pid,
        ppid,
        tty,
        starttime: pid as u64,
        state: ProcState::Sleeping,
        comm: comm.to_owned(),
    }
}

fn scan(stats: &[Stat]) -> Vec<Process> {
    scan_with(stats, |_| None)
}

fn scan_with(stats: &[Stat], cmdline: impl Fn(i32) -> Option<Vec<String>>) -> Vec<Process> {
    common::default_config();
    let mut cache = Verdicts::default();
    scan_harnesses_in(stats, &[], cmdline, &mut cache).unwrap()
}

fn pids(found: &[Process]) -> Vec<i32> {
    found.iter().map(|p| p.pid).collect()
}

fn parent_of(found: &[Process], pid: i32) -> Option<ProcessKey> {
    found.iter().find(|p| p.pid == pid).unwrap().parent
}

#[test]
fn should_keep_a_tty_less_harness_whose_ancestor_is_a_harness() {
    let stats = [
        stat(8_000_001, 1, TTY, "claude"),
        stat(8_000_002, 8_000_001, 0, "bash"),
        stat(8_000_003, 8_000_002, 0, "codex"),
    ];
    let found = scan(&stats);
    assert_eq!(pids(&found), [8_000_001, 8_000_003]);
    assert_eq!(found[1].tty, 0);
    assert_eq!(found[1].harness, Harness::Codex);
}

#[test]
fn should_record_the_outer_process_as_parent() {
    let stats = [
        stat(8_000_011, 1, TTY, "claude"),
        stat(8_000_012, 8_000_011, 0, "bash"),
        stat(8_000_013, 8_000_012, 0, "claude"),
    ];
    let found = scan(&stats);
    let outer = found[0].process_key();
    assert_eq!(parent_of(&found, 8_000_013), Some(outer));
    assert_eq!(parent_of(&found, 8_000_011), None);
}

#[test]
fn should_still_drop_codex_exec_when_it_is_nested() {
    let stats = [
        stat(8_000_021, 1, TTY, "claude"),
        stat(8_000_022, 8_000_021, 0, "bash"),
        stat(8_000_023, 8_000_022, 0, "codex"),
    ];
    let found = scan_with(&stats, |pid| {
        (pid == 8_000_023).then(|| vec!["codex".into(), "exec".into(), "fix it".into()])
    });
    assert_eq!(pids(&found), [8_000_021]);
}

#[test]
fn should_still_drop_a_non_interactive_verb_when_it_is_nested() {
    let stats = [
        stat(8_000_031, 1, TTY, "claude"),
        stat(8_000_032, 8_000_031, 0, "bash"),
        stat(8_000_033, 8_000_032, 0, "claude"),
    ];
    let found = scan_with(&stats, |pid| {
        (pid == 8_000_033).then(|| vec!["claude".into(), "mcp".into(), "serve".into()])
    });
    assert_eq!(pids(&found), [8_000_031]);
}

#[test]
fn should_keep_claude_print_when_it_is_nested() {
    let stats = [
        stat(8_000_041, 1, TTY, "claude"),
        stat(8_000_042, 8_000_041, 0, "bash"),
        stat(8_000_043, 8_000_042, 0, "claude"),
    ];
    let found = scan_with(&stats, |pid| {
        (pid == 8_000_043).then(|| vec!["claude".into(), "-p".into(), "hi".into()])
    });
    assert_eq!(pids(&found), [8_000_041, 8_000_043]);
}

#[test]
fn should_drop_a_tty_less_harness_when_no_ancestor_is_a_harness() {
    let stats = [
        stat(8_000_051, 1, 0, "claude"),
        stat(8_000_052, 8_000_051, 0, "bash"),
        stat(8_000_053, 8_000_052, 0, "codex"),
    ];
    let found = scan(&stats);
    assert!(found.is_empty());
}

#[test]
fn should_drop_a_harness_whose_direct_parent_is_a_harness() {
    let stats = [
        stat(8_000_061, 1, TTY, "claude"),
        stat(8_000_062, 8_000_061, 0, "claude"),
    ];
    assert_eq!(pids(&scan(&stats)), [8_000_061]);
}

#[test]
fn should_nest_two_levels_when_a_nested_harness_starts_another() {
    let stats = [
        stat(8_000_071, 1, TTY, "claude"),
        stat(8_000_072, 8_000_071, 0, "bash"),
        stat(8_000_073, 8_000_072, 0, "claude"),
        stat(8_000_074, 8_000_073, 0, "bash"),
        stat(8_000_075, 8_000_074, 0, "codex"),
    ];
    let found = scan(&stats);
    assert_eq!(pids(&found), [8_000_071, 8_000_073, 8_000_075]);
    assert_eq!(parent_of(&found, 8_000_073), Some(found[0].process_key()));
    assert_eq!(parent_of(&found, 8_000_075), Some(found[1].process_key()));
}

#[test]
fn should_point_at_the_outer_harness_when_the_nearest_one_was_a_dropped_self_spawn() {
    let stats = [
        stat(8_000_081, 1, TTY, "claude"),
        stat(8_000_082, 8_000_081, 0, "claude"),
        stat(8_000_083, 8_000_082, 0, "bash"),
        stat(8_000_084, 8_000_083, 0, "codex"),
    ];
    let found = scan(&stats);
    assert_eq!(pids(&found), [8_000_081, 8_000_084]);
    assert_eq!(parent_of(&found, 8_000_084), Some(found[0].process_key()));
}

#[test]
fn should_ignore_a_zombie_ancestor_when_walking_to_the_outer_harness() {
    let mut outer = stat(8_000_091, 1, TTY, "claude");
    outer.state = ProcState::Zombie;
    let stats = [
        outer,
        stat(8_000_092, 8_000_091, 0, "bash"),
        stat(8_000_093, 8_000_092, 0, "claude"),
    ];
    assert!(scan(&stats).is_empty());
}

#[test]
fn should_survive_a_parent_cycle_when_the_stats_are_inconsistent() {
    let stats = [
        stat(8_000_101, 8_000_102, 0, "bash"),
        stat(8_000_102, 8_000_101, 0, "bash"),
        stat(8_000_103, 8_000_101, 0, "claude"),
    ];
    assert!(scan(&stats).is_empty());
}
