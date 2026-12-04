mod common;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use switchboard::Harness;
use switchboard::model::events::{Descendant, TreeDiff};
use switchboard::model::tasks::ProcessOrigin;
use switchboard::process::{Process, ProcessKey, Trees};
use switchboard::sys::{ProcState, Stat};
use switchboard::wire::TREE_CHUNK;

const BOOT: u128 = 7;
const NOW: i64 = 1_000_000;

fn stat(pid: i32, ppid: i32, starttime: u64, comm: &str) -> Stat {
    Stat {
        pid,
        ppid,
        tty: 0,
        starttime,
        state: ProcState::Sleeping,
        comm: comm.to_owned(),
    }
}

fn harness(pid: i32, kind: Harness) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 34816,
        harness: kind,
        cwd: None,
        state: ProcState::Sleeping,
        starttime: 10,
        boot: BOOT,
        parent: None,
    }
}

fn harness_stat(pid: i32, comm: &str) -> Stat {
    Stat {
        tty: 34816,
        ..stat(pid, 1, 10, comm)
    }
}

fn key(pid: i32, starttime: u64) -> ProcessKey {
    ProcessKey {
        pid,
        starttime,
        boot: BOOT,
    }
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(String::from).collect()
}

fn claude_shell(command: &str) -> Vec<String> {
    let script = format!(
        "source /home/u/.claude/shell-snapshots/snapshot-bash-1.sh 2>/dev/null || true && eval '{}' < /dev/null && pwd -P >| /tmp/cwd",
        command.replace('\'', "'\\''")
    );
    vec!["/bin/bash".into(), "-c".into(), script]
}

#[derive(Default)]
struct Fake {
    cmdlines: RefCell<HashMap<i32, Vec<String>>>,
    reads: RefCell<HashMap<i32, usize>>,
    listeners: RefCell<HashSet<i32>>,
    asked: RefCell<Vec<Vec<i32>>>,
}

impl Fake {
    fn with(entries: &[(i32, Vec<String>)]) -> Fake {
        let fake = Fake::default();
        fake.cmdlines.borrow_mut().extend(entries.iter().cloned());
        fake
    }

    fn reads(&self, pid: i32) -> usize {
        self.reads.borrow().get(&pid).copied().unwrap_or(0)
    }

    fn observe(
        &self,
        trees: &mut Trees,
        harnesses: &[Process],
        stats: &[Stat],
        now: i64,
    ) -> Vec<TreeDiff> {
        common::default_config();
        trees.observe(
            harnesses,
            stats,
            BOOT,
            |pid| {
                *self.reads.borrow_mut().entry(pid).or_default() += 1;
                self.cmdlines.borrow().get(&pid).cloned()
            },
            |pids| {
                self.asked.borrow_mut().push(pids.to_vec());
                pids.iter()
                    .copied()
                    .filter(|pid| self.listeners.borrow().contains(pid))
                    .collect()
            },
            |starttime| Some(starttime as i64),
            now,
        )
    }
}

fn claude_fake() -> Fake {
    Fake::with(&[(100, words("claude --resume"))])
}

fn started(diffs: &[TreeDiff]) -> Vec<Descendant> {
    diffs.iter().flat_map(|d| d.started.clone()).collect()
}

fn pids(diffs: &[TreeDiff]) -> HashSet<i32> {
    started(diffs).iter().map(|d| d.key.pid).collect()
}

fn find(diffs: &[TreeDiff], pid: i32) -> Descendant {
    started(diffs)
        .into_iter()
        .find(|d| d.key.pid == pid)
        .unwrap_or_else(|| panic!("{pid} not started"))
}

#[test]
fn should_list_grandchildren_when_the_harness_has_a_nested_process_tree() {
    let fake = claude_fake();
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "bash"),
        stat(102, 101, 21, "cargo"),
        stat(103, 102, 22, "rustc"),
    ];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    assert_eq!(pids(&diffs), HashSet::from([101, 102, 103]));
}

#[test]
fn should_include_the_claude_tool_wrapper_when_it_has_no_controlling_tty() {
    let fake = Fake::with(&[(100, words("claude")), (101, claude_shell("cargo test"))]);
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "bash")];
    assert_eq!(stats[1].tty, 0);
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    assert_eq!(pids(&diffs), HashSet::from([101]));
}

#[test]
fn should_exclude_processes_when_they_belong_to_a_different_harness_tree() {
    let fake = Fake::with(&[(100, words("claude")), (200, words("codex"))]);
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "cargo"),
        harness_stat(200, "codex"),
        stat(201, 200, 21, "npm"),
        stat(300, 1, 22, "unrelated"),
    ];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude), harness(200, Harness::Codex)],
        &stats,
        NOW,
    );
    let claude: HashSet<i32> = diffs
        .iter()
        .filter(|d| d.harness.pid == 100)
        .flat_map(|d| d.started.iter().map(|s| s.key.pid))
        .collect();
    let codex: HashSet<i32> = diffs
        .iter()
        .filter(|d| d.harness.pid == 200)
        .flat_map(|d| d.started.iter().map(|s| s.key.pid))
        .collect();
    assert_eq!(claude, HashSet::from([101]));
    assert_eq!(codex, HashSet::from([201]));
}

#[test]
fn should_mark_a_direct_child_runner_with_the_unwrapped_command_when_its_argv_carries_the_claude_shell_snapshot_marker()
 {
    let fake = Fake::with(&[(100, words("claude")), (101, claude_shell("npm run dev"))]);
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "bash")];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    let runner = find(&diffs, 101);
    assert_eq!(runner.origin, ProcessOrigin::Runner);
    assert_eq!(runner.command.as_deref(), Some("npm run dev"));
}

#[test]
fn should_defer_a_direct_child_one_tick_when_its_comm_was_read_before_it_exec_ed_the_runner() {
    let fake = Fake::with(&[(100, words("claude")), (101, claude_shell("npm run dev"))]);
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let before_exec = [harness_stat(100, "claude"), stat(101, 100, 20, "claude")];
    assert!(pids(&fake.observe(&mut trees, &h, &before_exec, NOW)).is_empty());
    let after_exec = [harness_stat(100, "claude"), stat(101, 100, 20, "bash")];
    let diffs = fake.observe(&mut trees, &h, &after_exec, NOW + 500);
    assert_eq!(find(&diffs, 101).origin, ProcessOrigin::Runner);
}

#[test]
fn should_decide_a_direct_child_on_the_second_tick_when_its_comm_never_matches_argv0() {
    let fake = Fake::with(&[
        (100, words("claude")),
        (101, words("/usr/bin/python3 /home/u/bin/lsp-helper")),
    ]);
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "lsp-helper"),
    ];
    assert!(pids(&fake.observe(&mut trees, &h, &stats, NOW)).is_empty());
    let diffs = fake.observe(&mut trees, &h, &stats, NOW + 500);
    assert_eq!(find(&diffs, 101).origin, ProcessOrigin::Direct);
}

#[test]
fn should_unwrap_the_eval_argument_when_the_command_contains_escaped_single_quotes() {
    let args = claude_shell("echo 'a b' && grep -r 'x' .");
    assert_eq!(
        Harness::Claude.tool_runner("bash", &args).as_deref(),
        Some("echo 'a b' && grep -r 'x' .")
    );
}

#[test]
fn should_mark_processes_under_the_runner_as_tool() {
    let fake = Fake::with(&[
        (100, words("claude")),
        (101, claude_shell("cargo test")),
        (102, words("cargo test")),
        (103, words("rustc --edition 2024")),
    ]);
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "bash"),
        stat(102, 101, 21, "cargo"),
        stat(103, 102, 22, "rustc"),
    ];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    assert_eq!(find(&diffs, 102).origin, ProcessOrigin::Tool);
    assert_eq!(find(&diffs, 102).command.as_deref(), Some("cargo test"));
    assert_eq!(find(&diffs, 103).origin, ProcessOrigin::Tool);
    assert_eq!(
        find(&diffs, 103).command.as_deref(),
        Some("rustc --edition 2024")
    );
}

#[test]
fn should_mark_rust_analyzer_as_direct_when_it_is_a_direct_child_of_claude() {
    let fake = Fake::with(&[
        (100, words("claude")),
        (101, words("rust-analyzer")),
        (102, words("rust-analyzer-proc-macro-srv")),
    ]);
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "rust-analyzer"),
        stat(102, 101, 21, "rust-analyzer-p"),
    ];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    assert_eq!(find(&diffs, 101).origin, ProcessOrigin::Direct);
    assert_eq!(find(&diffs, 101).command.as_deref(), Some("rust-analyzer"));
    assert_eq!(find(&diffs, 102).origin, ProcessOrigin::Direct);
}

#[test]
fn should_mark_a_shell_child_as_direct_when_it_lacks_the_shell_snapshot_marker() {
    let fake = Fake::with(&[
        (100, words("claude")),
        (
            101,
            vec!["bash".into(), "-c".into(), "plugin-helper --serve".into()],
        ),
    ]);
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "bash")];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    assert_eq!(find(&diffs, 101).origin, ProcessOrigin::Direct);
}

#[test]
fn should_mark_a_pi_bash_c_direct_child_as_runner() {
    let fake = Fake::with(&[
        (100, words("pi")),
        (101, vec!["/bin/bash".into(), "-c".into(), "ls -la".into()]),
        (102, words("ls -la")),
    ]);
    let stats = [
        harness_stat(100, "pi"),
        stat(101, 100, 20, "bash"),
        stat(102, 101, 21, "ls"),
    ];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Pi)],
        &stats,
        NOW,
    );
    assert_eq!(find(&diffs, 101).origin, ProcessOrigin::Runner);
    assert_eq!(find(&diffs, 101).command.as_deref(), Some("ls -la"));
    assert_eq!(find(&diffs, 102).origin, ProcessOrigin::Tool);
}

#[test]
fn should_mark_every_codex_descendant_unknown_when_the_adapter_has_no_runner() {
    let fake = Fake::with(&[
        (100, words("codex")),
        (101, vec!["/bin/bash".into(), "-c".into(), "ls".into()]),
        (102, words("ls")),
    ]);
    let stats = [
        harness_stat(100, "codex"),
        stat(101, 100, 20, "bash"),
        stat(102, 101, 21, "ls"),
    ];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Codex)],
        &stats,
        NOW,
    );
    assert_eq!(started(&diffs).len(), 2);
    assert!(
        started(&diffs)
            .iter()
            .all(|d| d.origin == ProcessOrigin::Unknown)
    );
    assert_eq!(
        Harness::Codex.tool_runner("bash", &["bash".into(), "-c".into(), "ls".into()]),
        None
    );
}

#[test]
fn should_send_full_true_with_every_current_descendant_when_a_harness_is_first_observed() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "a"),
        stat(102, 100, 21, "b"),
    ];
    let first = fake.observe(&mut trees, &[harness(100, Harness::Claude)], &stats, NOW);
    assert_eq!(first.len(), 1);
    assert!(first[0].full);
    assert_eq!(pids(&first), HashSet::from([101, 102]));
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "a"),
        stat(102, 100, 21, "b"),
        stat(103, 100, 22, "c"),
    ];
    let second = fake.observe(
        &mut trees,
        &[harness(100, Harness::Claude)],
        &stats,
        NOW + 500,
    );
    assert_eq!(second.len(), 1);
    assert!(!second[0].full);
    assert_eq!(pids(&second), HashSet::from([103]));
}

#[test]
fn should_report_a_key_as_ended_once_when_it_disappears_from_the_process_list() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    fake.observe(
        &mut trees,
        &h,
        &[harness_stat(100, "claude"), stat(101, 100, 20, "a")],
        NOW,
    );
    let gone = fake.observe(&mut trees, &h, &[harness_stat(100, "claude")], NOW + 500);
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0].ended, vec![key(101, 20)]);
    assert!(
        fake.observe(&mut trees, &h, &[harness_stat(100, "claude")], NOW + 1000)
            .is_empty()
    );
}

#[test]
fn should_report_an_end_and_a_start_when_a_pid_is_reused_with_a_new_starttime() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    fake.observe(
        &mut trees,
        &h,
        &[harness_stat(100, "claude"), stat(101, 100, 20, "a")],
        NOW,
    );
    let reused = fake.observe(
        &mut trees,
        &h,
        &[harness_stat(100, "claude"), stat(101, 100, 90, "b")],
        NOW + 500,
    );
    assert_eq!(reused.len(), 1);
    assert_eq!(reused[0].ended, vec![key(101, 20)]);
    assert_eq!(
        reused[0].started.iter().map(|d| d.key).collect::<Vec<_>>(),
        vec![key(101, 90)]
    );
}

#[test]
fn should_keep_a_descendant_tracked_when_it_reparents_to_pid_1_and_is_still_alive() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    fake.observe(
        &mut trees,
        &h,
        &[
            harness_stat(100, "claude"),
            stat(101, 100, 20, "a"),
            stat(102, 101, 21, "server"),
        ],
        NOW,
    );
    let after = fake.observe(
        &mut trees,
        &h,
        &[harness_stat(100, "claude"), stat(102, 1, 21, "server")],
        NOW + 500,
    );
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].ended, vec![key(101, 20)]);
    assert!(
        fake.observe(
            &mut trees,
            &h,
            &[harness_stat(100, "claude"), stat(102, 1, 21, "server")],
            NOW + 1000
        )
        .is_empty()
    );
    let dead = fake.observe(&mut trees, &h, &[harness_stat(100, "claude")], NOW + 1500);
    assert_eq!(dead[0].ended, vec![key(102, 21)]);
}

#[test]
fn should_read_cmdline_only_once_when_a_key_persists_across_ticks() {
    let fake = Fake::with(&[(100, words("claude")), (101, words("cargo build"))]);
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "cargo")];
    for tick in 0..5 {
        fake.observe(&mut trees, &h, &stats, NOW + tick * 500);
    }
    assert_eq!(fake.reads(101), 1);
}

#[test]
fn should_reread_cmdline_on_the_next_tick_when_a_child_still_carries_the_harness_argv() {
    let fake = Fake::with(&[
        (100, words("claude --resume")),
        (101, words("claude --resume")),
    ]);
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "claude")];
    let first = fake.observe(&mut trees, &h, &stats, NOW);
    assert!(pids(&first).is_empty());
    fake.cmdlines
        .borrow_mut()
        .insert(101, words("rust-analyzer"));
    let second = fake.observe(&mut trees, &h, &stats, NOW + 500);
    assert_eq!(find(&second, 101).command.as_deref(), Some("rust-analyzer"));
    assert_eq!(fake.reads(101), 2);
}

#[test]
fn should_report_a_key_in_listening_when_it_binds_within_ten_seconds_of_first_being_seen() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let start = NOW as u64;
    let stats = [harness_stat(100, "claude"), stat(101, 100, start, "node")];
    let first = fake.observe(&mut trees, &h, &stats, NOW);
    assert!(!find(&first, 101).listening);
    assert!(fake.observe(&mut trees, &h, &stats, NOW + 2_000).is_empty());
    fake.listeners.borrow_mut().insert(101);
    let bound = fake.observe(&mut trees, &h, &stats, NOW + 4_000);
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].listening, vec![key(101, start)]);
    assert!(fake.observe(&mut trees, &h, &stats, NOW + 4_500).is_empty());
}

#[test]
fn should_mark_a_new_key_listening_when_it_already_listens_on_first_sight() {
    let fake = claude_fake();
    fake.listeners.borrow_mut().insert(101);
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, NOW as u64, "node"),
    ];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    assert!(find(&diffs, 101).listening);
    assert!(diffs[0].listening.is_empty());
}

#[test]
fn should_stop_rechecking_listening_when_a_key_is_older_than_ten_seconds() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, NOW as u64, "node"),
    ];
    fake.observe(&mut trees, &h, &stats, NOW);
    fake.asked.borrow_mut().clear();
    fake.listeners.borrow_mut().insert(101);
    assert!(
        fake.observe(&mut trees, &h, &stats, NOW + 10_500)
            .is_empty()
    );
    assert!(fake.asked.borrow().is_empty());
}

#[test]
fn should_keep_rechecking_a_tool_process_for_listening_every_five_seconds_after_the_first_ten() {
    let fake = Fake::with(&[
        (100, words("claude --resume")),
        (101, claude_shell("npm run dev")),
    ]);
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let start = NOW as u64;
    let stats = [harness_stat(100, "claude"), stat(101, 100, start, "bash")];
    assert_eq!(
        find(&fake.observe(&mut trees, &h, &stats, NOW), 101).origin,
        ProcessOrigin::Runner
    );
    fake.asked.borrow_mut().clear();
    assert!(
        fake.observe(&mut trees, &h, &stats, NOW + 10_500)
            .is_empty()
    );
    assert_eq!(fake.asked.borrow().len(), 1);
    assert!(
        fake.observe(&mut trees, &h, &stats, NOW + 12_000)
            .is_empty()
    );
    assert_eq!(fake.asked.borrow().len(), 1);
    fake.listeners.borrow_mut().insert(101);
    let bound = fake.observe(&mut trees, &h, &stats, NOW + 16_000);
    assert_eq!(bound.len(), 1);
    assert_eq!(bound[0].listening, vec![key(101, start)]);
    assert!(
        fake.observe(&mut trees, &h, &stats, NOW + 30_000)
            .is_empty()
    );
    assert_eq!(fake.asked.borrow().len(), 2);
}

#[test]
fn should_batch_the_listening_call_once_per_tick_over_new_and_recheck_keys() {
    let fake = Fake::with(&[(100, words("claude")), (200, words("claude"))]);
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude), harness(200, Harness::Claude)];
    let old = [
        harness_stat(100, "claude"),
        harness_stat(200, "claude"),
        stat(101, 100, 5, "old"),
        stat(201, 200, NOW as u64, "young"),
    ];
    fake.observe(&mut trees, &h, &old, NOW);
    fake.asked.borrow_mut().clear();
    let mut stats = old.to_vec();
    stats.push(stat(102, 100, NOW as u64 + 500, "new"));
    fake.observe(&mut trees, &h, &stats, NOW + 500);
    let asked = fake.asked.borrow();
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked[0].iter().copied().collect::<HashSet<_>>(),
        HashSet::from([102, 201])
    );
}

#[test]
fn should_split_started_entries_across_diffs_when_more_than_tree_chunk_appear_at_once() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    fake.observe(&mut trees, &h, &[harness_stat(100, "claude")], NOW);
    let mut stats = vec![harness_stat(100, "claude")];
    let count = TREE_CHUNK * 2 + 3;
    for n in 0..count as i32 {
        stats.push(stat(1000 + n, 100, 20 + n as u64, "w"));
    }
    let diffs = fake.observe(&mut trees, &h, &stats, NOW + 500);
    assert_eq!(diffs.len(), 3);
    assert!(
        diffs
            .iter()
            .all(|d| d.started.len() <= TREE_CHUNK && !d.full)
    );
    assert_eq!(
        diffs.iter().map(|d| d.more).collect::<Vec<_>>(),
        vec![true, true, false]
    );
    assert_eq!(pids(&diffs).len(), count);
    for diff in &diffs {
        switchboard::wire::encode(&switchboard::model::events::Event {
            at: NOW,
            kind: switchboard::model::events::EventKind::ProcessTreeObserved(diff.clone()),
        })
        .unwrap();
    }
}

#[test]
fn should_mark_every_chunk_full_and_all_but_the_last_as_more_when_a_first_observation_spans_chunks()
{
    let fake = claude_fake();
    let mut stats = vec![harness_stat(100, "claude")];
    for n in 0..TREE_CHUNK as i32 + 1 {
        stats.push(stat(1000 + n, 100, 20 + n as u64, "w"));
    }
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    let flags: Vec<(bool, bool)> = diffs.iter().map(|d| (d.full, d.more)).collect();
    assert_eq!(flags, vec![(true, true), (true, false)]);
}

#[test]
fn should_send_nothing_when_a_tick_has_no_changes() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "a")];
    assert_eq!(fake.observe(&mut trees, &h, &stats, NOW).len(), 1);
    assert!(fake.observe(&mut trees, &h, &stats, NOW + 500).is_empty());
}

#[test]
fn should_drop_a_harness_state_without_sending_a_diff_when_the_harness_leaves_the_scan() {
    let fake = claude_fake();
    let mut trees = Trees::default();
    let h = [harness(100, Harness::Claude)];
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "a")];
    fake.observe(&mut trees, &h, &stats, NOW);
    assert!(
        fake.observe(&mut trees, &[], &[stat(101, 1, 20, "a")], NOW + 500)
            .is_empty()
    );
    let back = fake.observe(&mut trees, &h, &stats, NOW + 1000);
    assert!(back[0].full);
    assert_eq!(pids(&back), HashSet::from([101]));
}

#[test]
fn should_skip_zombie_children_when_walking_the_tree() {
    let fake = claude_fake();
    let zombie = Stat {
        state: ProcState::Zombie,
        ..stat(102, 100, 21, "z")
    };
    let stats = [harness_stat(100, "claude"), stat(101, 100, 20, "a"), zombie];
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude)],
        &stats,
        NOW,
    );
    assert_eq!(pids(&diffs), HashSet::from([101]));
}

#[test]
fn should_report_wakes_true_for_claude_and_false_for_codex_and_pi_when_reading_harness_rules() {
    assert!(Harness::Claude.rules().wakes);
    assert!(!Harness::Codex.rules().wakes);
    assert!(!Harness::Pi.rules().wakes);
}

#[test]
fn should_find_no_runner_when_the_comm_is_not_a_shell() {
    let args = claude_shell("ls");
    assert_eq!(Harness::Claude.tool_runner("node", &args), None);
    assert_eq!(
        Harness::Pi.tool_runner("python3", &["python3".into(), "-c".into(), "x".into()]),
        None
    );
    assert_eq!(Harness::Pi.tool_runner("bash", &["bash".into()]), None);
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use switchboard::sys;
    use switchboard::sys::linux::listening_inodes;

    const TCP_HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
    const UNIX_HEADER: &str = "Num       RefCount Protocol Flags    Type St Inode Path\n";

    #[test]
    fn should_find_a_tcp_listener_when_the_socket_inode_is_in_state_0a() {
        let tcp = format!(
            "{TCP_HEADER}   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0\n"
        );
        assert!(listening_inodes(&tcp, "", "").contains(&4242));
        let tcp6 = format!(
            "{TCP_HEADER}   0: 00000000000000000000000000000000:1F90 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0000000000000000 100 0 0 10 0\n"
        );
        assert!(listening_inodes("", &tcp6, "").contains(&4343));
    }

    #[test]
    fn should_not_find_a_listener_when_the_tcp_row_is_established() {
        let tcp = format!(
            "{TCP_HEADER}   1: 0100007F:1F90 0100007F:D431 01 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 20 4 30 10 -1\n"
        );
        assert!(listening_inodes(&tcp, "", "").is_empty());
    }

    #[test]
    fn should_find_a_unix_listener_when_the_row_carries_the_0x10000_flag() {
        let unix = format!(
            "{UNIX_HEADER}0000000000000000: 00000002 00000000 00010000 0001 01 5151 /run/user/1000/app.sock\n0000000000000000: 00000003 00000000 00000000 0001 03 5252 /run/user/1000/other.sock\n"
        );
        let found = listening_inodes("", "", &unix);
        assert!(found.contains(&5151));
        assert!(!found.contains(&5252));
    }

    #[test]
    fn should_report_a_spawned_tcp_listeners_pid_when_listening_is_called_on_linux() {
        let mut server = Command::new("python3")
            .args(["-I", "-S", "-c", "import socket,time\ns=socket.socket()\ns.bind(('127.0.0.1',0))\ns.listen()\nprint('ready',flush=True)\ntime.sleep(30)"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(server.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        let mut idle = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let server_pid = server.id() as i32;
        let idle_pid = idle.id() as i32;
        let found = sys::listening(&[idle_pid, server_pid]);
        let _ = server.kill();
        let _ = server.wait();
        let _ = idle.kill();
        let _ = idle.wait();
        assert!(found.contains(&server_pid), "{found:?}");
        assert!(!found.contains(&idle_pid));
    }

    #[test]
    fn should_convert_starttime_to_within_a_few_seconds_of_now_when_a_child_was_just_spawned() {
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let stat = sys::stat(child.id() as i32).unwrap().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        let started = sys::started_ms(stat.starttime).unwrap();
        let now = chrono::Utc::now().timestamp_millis();
        assert!(
            (now - started).abs() < 3_000,
            "started {started}, now {now}"
        );
    }
}

#[test]
fn should_not_count_the_nested_harnesss_tools_as_the_parents_tasks() {
    let fake = Fake::with(&[
        (100, words("claude")),
        (101, claude_shell("claude -p hi")),
        (102, words("claude -p hi")),
        (103, words("cargo test")),
    ]);
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "bash"),
        stat(102, 101, 21, "claude"),
        stat(103, 102, 22, "cargo"),
    ];
    let nested = Process {
        pid: 102,
        starttime: 21,
        tty: 0,
        parent: Some(key(100, 10)),
        ..harness(102, Harness::Claude)
    };
    let diffs = fake.observe(
        &mut Trees::default(),
        &[harness(100, Harness::Claude), nested],
        &stats,
        NOW,
    );
    let outer: Vec<_> = diffs
        .iter()
        .filter(|d| d.harness == key(100, 10))
        .cloned()
        .collect();
    let inner: Vec<_> = diffs
        .iter()
        .filter(|d| d.harness == key(102, 21))
        .cloned()
        .collect();
    assert_eq!(pids(&outer), HashSet::from([101]));
    assert_eq!(pids(&inner), HashSet::from([103]));
}

#[test]
fn should_drop_a_descendant_already_counted_when_it_later_becomes_a_nested_harness() {
    let fake = Fake::with(&[
        (100, words("claude")),
        (101, claude_shell("claude")),
        (102, words("claude --resume")),
    ]);
    let stats = [
        harness_stat(100, "claude"),
        stat(101, 100, 20, "bash"),
        stat(102, 101, 21, "claude"),
    ];
    let mut trees = Trees::default();
    let outer = harness(100, Harness::Claude);
    let first = fake.observe(&mut trees, std::slice::from_ref(&outer), &stats, NOW);
    assert_eq!(pids(&first), HashSet::from([101, 102]));
    let nested = Process {
        pid: 102,
        starttime: 21,
        tty: 0,
        parent: Some(key(100, 10)),
        ..harness(102, Harness::Claude)
    };
    let second = fake.observe(&mut trees, &[outer, nested], &stats, NOW + 2000);
    let ended: HashSet<i32> = second
        .iter()
        .filter(|d| d.harness == key(100, 10))
        .flat_map(|d| d.ended.iter().map(|k| k.pid))
        .collect();
    assert_eq!(ended, HashSet::from([102]));
}
