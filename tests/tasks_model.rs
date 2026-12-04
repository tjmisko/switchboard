mod common;

use switchboard::model::events::{
    Action, Descendant, Event, EventKind, Hook, SourceTask, TaskDeclared, TreeDiff,
};
use switchboard::model::tasks::{
    Candidate, Classifier, Decided, EndReason, Origin, ProcessOrigin, Role, ServiceState, Signal,
    TASK_EXPIRE_MS, Task, TaskId, TaskKind, Tasks,
};
use switchboard::{Harness, Process, Switchboard, process::ProcessKey};

const HARNESS: i32 = 1;

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 1,
        boot: 1,
    }
}

fn id(name: &str) -> TaskId {
    TaskId::Harness(name.into())
}

fn declared(
    name: &str,
    kind: TaskKind,
    command: Option<&str>,
    role: Option<Role>,
    start: i64,
) -> TaskDeclared {
    TaskDeclared {
        key: None,
        session: "s".into(),
        id: id(name),
        kind,
        command: command.map(str::to_owned),
        role,
        start,
    }
}

fn bash(name: &str, command: &str, start: i64) -> TaskDeclared {
    declared(name, TaskKind::Process, Some(command), None, start)
}

fn process(pid: i32, ppid: i32, start: i64, command: &str, origin: ProcessOrigin) -> Descendant {
    Descendant {
        key: key(pid),
        ppid,
        start,
        command: Some(command.into()),
        origin,
        listening: false,
    }
}

fn diff(started: Vec<Descendant>, ended: Vec<ProcessKey>) -> TreeDiff {
    TreeDiff {
        harness: key(HARNESS),
        full: false,
        more: false,
        started,
        ended,
        listening: Vec::new(),
    }
}

fn task<'a>(tasks: &'a Tasks, name: &str) -> &'a Task {
    tasks.task(&id(name)).unwrap()
}

fn in_turn(at: i64) -> Tasks {
    let mut tasks = Tasks::default();
    tasks.turn_started(at);
    tasks
}

fn none() -> Classifier {
    Classifier::default()
}

#[test]
fn should_bind_a_declared_task_to_the_observed_runner_when_the_commands_match_exactly_within_the_declaring_turn()
 {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "npm test",
                ProcessOrigin::Runner,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.declared(&bash("b1", "npm test", 1_600));
    let bound = task(&tasks, "b1");
    assert_eq!(bound.pid, Some(key(10)));
    assert_eq!(bound.origin, Origin::Both);
}

#[test]
fn should_not_bind_a_declared_task_when_the_observed_command_differs_by_one_character() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "npm tests",
                ProcessOrigin::Runner,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.declared(&bash("b1", "npm test", 1_600));
    assert_eq!(task(&tasks, "b1").pid, None);
    assert_eq!(task(&tasks, "b1").origin, Origin::Declared);
}

#[test]
fn should_not_bind_a_declared_task_when_the_observed_process_started_before_the_declaring_turn() {
    let mut tasks = in_turn(10_000);
    tasks.observed(
        &diff(
            vec![process(10, HARNESS, 8_999, "npm test", ProcessOrigin::Tool)],
            vec![],
        ),
        10_000,
    );
    tasks.declared(&bash("b1", "npm test", 10_500));
    assert_eq!(task(&tasks, "b1").pid, None);
}

#[test]
fn should_bind_when_the_observation_arrives_after_the_declaration_within_the_slack() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("late", "cargo test", 1_500));
    tasks.declared(&bash("too-late", "cargo build", 1_500));
    assert_eq!(task(&tasks, "late").pid, None);
    tasks.observed(
        &diff(
            vec![
                process(10, HARNESS, 3_500, "cargo test", ProcessOrigin::Tool),
                process(11, HARNESS, 3_501, "cargo build", ProcessOrigin::Tool),
            ],
            vec![],
        ),
        3_600,
    );
    assert_eq!(task(&tasks, "late").pid, Some(key(10)));
    assert_eq!(task(&tasks, "too-late").pid, None);
}

#[test]
fn should_bind_the_latest_match_when_several_observed_roots_share_the_command() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![
                process(10, HARNESS, 1_100, "make", ProcessOrigin::Tool),
                process(11, HARNESS, 1_400, "make", ProcessOrigin::Tool),
                process(12, HARNESS, 9_000, "make", ProcessOrigin::Tool),
            ],
            vec![],
        ),
        1_500,
    );
    tasks.declared(&bash("a", "make", 1_500));
    tasks.declared(&bash("b", "make", 1_500));
    assert_eq!(task(&tasks, "a").pid, Some(key(11)));
    assert_eq!(task(&tasks, "b").pid, Some(key(10)));
}

#[test]
fn should_end_a_bound_task_as_exited_when_its_process_appears_in_a_diffs_ended_list() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(10, HARNESS, 1_500, "npm test", ProcessOrigin::Tool)],
            vec![],
        ),
        1_500,
    );
    tasks.declared(&bash("b1", "npm test", 1_600));
    tasks.observed(&diff(vec![], vec![key(10)]), 5_000);
    assert_eq!(task(&tasks, "b1").end, Some((5_000, EndReason::Exited)));
    assert_eq!(tasks.observed_processes().count(), 0);
}

#[test]
fn should_end_an_open_declared_task_as_withdrawn_when_a_snapshot_omits_it_after_an_earlier_snapshot_listed_it()
 {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("a", "x", 1_100));
    tasks.declared(&bash("b", "y", 1_100));
    tasks.snapshot(&[bash("a", "x", 1_100), bash("b", "y", 1_100)], 1_500);
    tasks.snapshot(&[bash("b", "y", 1_100)], 2_000);
    assert_eq!(task(&tasks, "a").end, Some((2_000, EndReason::Withdrawn)));
    assert_eq!(task(&tasks, "b").end, None);
}

#[test]
fn should_end_a_declared_task_as_withdrawn_when_a_snapshot_omits_it_and_no_snapshot_ever_listed_it()
{
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("a", "x", 1_100));
    tasks.snapshot(&[bash("other-id", "x", 1_100)], 2_000);
    assert_eq!(task(&tasks, "a").end, Some((2_000, EndReason::Withdrawn)));
    assert_eq!(task(&tasks, "other-id").end, None);
}

#[test]
fn should_end_a_shell_moved_to_the_background_when_it_was_stopped_before_the_run_ended() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("bmoved", "cargo test | tail -30", 601_000));
    tasks.turn_ended(606_000, false);
    tasks.snapshot(&[], 606_000);
    assert_eq!(
        task(&tasks, "bmoved").end,
        Some((606_000, EndReason::Withdrawn))
    );
}

#[test]
fn should_keep_an_observed_process_open_when_a_snapshot_omits_it() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(10, HARNESS, 1_500, "npm test", ProcessOrigin::Tool)],
            vec![],
        ),
        1_500,
    );
    tasks.turn_ended(2_000, false);
    tasks.snapshot(&[], 2_000);
    let observed = tasks.task(&TaskId::Process(key(10))).unwrap();
    assert_eq!(observed.end, None);
}

#[test]
fn should_keep_a_source_service_open_when_a_snapshot_omits_it() {
    let mut tasks = in_turn(1_000);
    tasks.source(
        "queue",
        &[SourceTask {
            id: "dev".into(),
            name: "dev".into(),
            session: Some("s".into()),
            agent_pid: None,
            role: switchboard::model::tasks::Role::Service,
            command: Some("npm run dev".into()),
            start: 1_100,
            port: Some(5173),
            state: ServiceState::Ready,
        }],
        1_200,
    );
    tasks.snapshot(&[], 2_000);
    assert_eq!(task(&tasks, "queue:dev").end, None);
}

#[test]
fn should_keep_a_task_open_when_a_snapshot_lists_it() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("a", "x", 1_100));
    tasks.snapshot(&[bash("a", "x", 1_100)], 2_000);
    tasks.snapshot(&[bash("a", "x", 1_100)], 3_000);
    assert_eq!(task(&tasks, "a").end, None);
    assert_eq!(tasks.tasks().len(), 1);
}

#[test]
fn should_declare_a_task_when_a_snapshot_lists_an_id_never_seen_before() {
    let mut tasks = Tasks::default();
    tasks.snapshot(
        &[declared("agent", TaskKind::Agent, None, None, 500)],
        2_000,
    );
    let found = task(&tasks, "agent");
    assert_eq!(found.kind, TaskKind::Agent);
    assert_eq!(found.start, 500);
    assert_eq!(found.end, None);
}

#[test]
fn should_expire_an_unbound_declared_task_when_it_has_been_open_past_two_hours() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("a", "x", 1_000));
    tasks.expire(1_000 + TASK_EXPIRE_MS - 1);
    assert_eq!(task(&tasks, "a").end, None);
    tasks.expire(1_000 + TASK_EXPIRE_MS + 5);
    assert_eq!(
        task(&tasks, "a").end,
        Some((1_000 + TASK_EXPIRE_MS, EndReason::Expired))
    );
}

#[test]
fn should_not_expire_a_bound_task_when_it_has_been_open_past_two_hours() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_200,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_200,
    );
    tasks.declared(&bash("a", "npm run dev", 1_300));
    tasks.expire(1_000 + 3 * TASK_EXPIRE_MS);
    assert_eq!(task(&tasks, "a").end, None);
}

#[test]
fn should_ignore_a_task_ended_when_the_task_already_ended() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("a", "x", 1_000));
    tasks.ended(&id("a"), EndReason::Exited, 2_000);
    tasks.ended(&id("a"), EndReason::Withdrawn, 3_000);
    tasks.ended(&id("unknown"), EndReason::Exited, 3_000);
    assert_eq!(task(&tasks, "a").end, Some((2_000, EndReason::Exited)));
    assert_eq!(tasks.tasks().len(), 1);
}

#[test]
fn should_ignore_a_repeated_task_started_when_the_id_is_already_known() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared("a", TaskKind::Process, None, None, 1_000));
    tasks.declared(&declared(
        "a",
        TaskKind::Agent,
        Some("npm test"),
        Some(Role::Work),
        5_000,
    ));
    tasks.declared(&declared(
        "a",
        TaskKind::Agent,
        Some("other"),
        Some(Role::Service),
        6_000,
    ));
    assert_eq!(tasks.tasks().len(), 1);
    let found = task(&tasks, "a");
    assert_eq!(found.kind, TaskKind::Process);
    assert_eq!(found.start, 1_000);
    assert_eq!(found.command.as_deref(), Some("npm test"));
    assert_eq!(found.role, Some(Role::Work));
}

#[test]
fn should_make_a_timer_when_a_process_declaration_is_a_plain_sleep() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("t", "sleep 300", 1_000));
    tasks.declared(&declared(
        "s",
        TaskKind::Agent,
        Some("sleep 300"),
        None,
        1_000,
    ));
    assert_eq!(task(&tasks, "t").kind, TaskKind::Timer);
    assert_eq!(task(&tasks, "s").kind, TaskKind::Agent);
}

#[test]
fn should_keep_only_the_last_sixty_four_ended_tasks_when_many_end() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("open", "x", 1_000));
    for n in 0..100 {
        let name = format!("t{n}");
        tasks.declared(&bash(&name, "x", 1_000 + n));
        tasks.ended(&id(&name), EndReason::Exited, 2_000 + n);
    }
    assert_eq!(tasks.tasks().iter().filter(|t| t.end.is_some()).count(), 64);
    assert!(tasks.task(&id("open")).is_some());
    assert!(tasks.task(&id("t99")).is_some());
    assert!(tasks.task(&id("t0")).is_none());
}

#[test]
fn should_treat_a_direct_child_of_the_harness_as_infrastructure_when_it_starts_during_a_turn() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                61_000,
                "rust-analyzer",
                ProcessOrigin::Direct,
            )],
            vec![],
        ),
        61_000,
    );
    assert!(tasks.infrastructure(&key(10)));
    tasks.turn_ended(90_000, false);
    assert!(tasks.tasks().is_empty());
}

#[test]
fn should_treat_an_unknown_origin_process_as_infrastructure_when_it_started_before_the_first_turn()
{
    let mut tasks = Tasks::default();
    tasks.observed(
        &diff(
            vec![process(10, HARNESS, 500, "helper", ProcessOrigin::Unknown)],
            vec![],
        ),
        500,
    );
    assert!(tasks.infrastructure(&key(10)));
    tasks.turn_started(1_000);
    tasks.observed(
        &diff(
            vec![process(11, HARNESS, 1_500, "later", ProcessOrigin::Unknown)],
            vec![],
        ),
        1_500,
    );
    tasks.observed(
        &diff(
            vec![process(12, HARNESS, 1_500, "tool", ProcessOrigin::Tool)],
            vec![],
        ),
        1_500,
    );
    assert!(tasks.infrastructure(&key(10)));
    assert!(!tasks.infrastructure(&key(11)));
    assert!(!tasks.infrastructure(&key(12)));
    assert!(!tasks.infrastructure(&key(99)));
}

#[test]
fn should_make_a_task_when_an_unknown_origin_process_starts_in_a_turn_and_outlives_it() {
    let mut tasks = Tasks::default();
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                500,
                "mcp-server",
                ProcessOrigin::Unknown,
            )],
            vec![],
        ),
        500,
    );
    tasks.turn_started(1_000);
    tasks.observed(
        &diff(
            vec![
                process(
                    11,
                    HARNESS,
                    1_500,
                    "/bin/bash -lc cargo test",
                    ProcessOrigin::Unknown,
                ),
                process(12, 11, 1_600, "cargo test", ProcessOrigin::Unknown),
            ],
            vec![],
        ),
        1_600,
    );
    tasks.turn_ended(4_000, false);
    let made: Vec<&TaskId> = tasks.tasks().iter().map(|task| &task.id).collect();
    assert_eq!(made, vec![&TaskId::Process(key(11))]);
}

#[test]
fn should_bind_a_declared_task_to_an_unknown_origin_process_started_in_the_turn() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "npm test",
                ProcessOrigin::Unknown,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.declared(&bash("b1", "npm test", 1_600));
    assert_eq!(task(&tasks, "b1").pid, Some(key(10)));
}

#[test]
fn should_not_make_a_task_when_a_tool_process_ends_before_the_turn_ends() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "cargo build",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.observed(&diff(vec![], vec![key(10)]), 3_000);
    tasks.turn_ended(4_000, false);
    assert!(tasks.tasks().is_empty());
}

#[test]
fn should_make_a_task_when_a_tool_process_is_still_alive_at_turn_end() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.turn_ended(4_000, false);
    assert!(!tasks.in_turn());
    let made = tasks.task(&TaskId::Process(key(10))).unwrap();
    assert_eq!(made.kind, TaskKind::Process);
    assert_eq!(made.origin, Origin::Observed);
    assert_eq!(made.pid, Some(key(10)));
    assert_eq!(made.start, 1_500);
    assert_eq!(made.command.as_deref(), Some("npm run dev"));
    tasks.observed(&diff(vec![], vec![key(10)]), 9_000);
    assert_eq!(
        tasks.task(&TaskId::Process(key(10))).unwrap().end,
        Some((9_000, EndReason::Exited))
    );
}

#[test]
fn should_not_make_a_task_when_a_process_started_before_the_turn() {
    let mut tasks = in_turn(1_000);
    tasks.turn_ended(2_000, false);
    tasks.turn_started(10_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                5_000,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        10_000,
    );
    tasks.turn_ended(12_000, false);
    assert!(tasks.tasks().is_empty());
}

#[test]
fn should_end_the_turn_without_making_a_task_when_the_turn_end_is_a_pane_title_hint() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.turn_ended(4_000, true);
    assert!(tasks.tasks().is_empty());
    assert!(!tasks.in_turn());
}

#[test]
fn should_start_a_fresh_turn_when_a_prompt_follows_a_pane_title_hint_and_a_stop_ends_it() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.declared(&bash("old", "cargo test", 1_600));
    tasks.turn_ended(4_000, true);
    assert_eq!(
        tasks.status_candidate(false, true, &none()).0,
        Candidate::Waiting
    );
    tasks.turn_started(5_000);
    assert!(tasks.in_turn());
    let interrupted = tasks.task(&TaskId::Process(key(10))).unwrap();
    assert_eq!(interrupted.turn, 1_000);
    tasks.observed(
        &diff(
            vec![process(
                11,
                HARNESS,
                5_500,
                "cargo build",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        5_500,
    );
    tasks.turn_ended(6_000, false);
    let fresh = tasks.task(&TaskId::Process(key(11))).unwrap();
    assert_eq!(fresh.turn, 5_000);
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (
            Candidate::Waiting,
            Decided::Work(id("old"), Signal::Default)
        )
    );
    tasks.ended(&id("old"), EndReason::Exited, 6_500);
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (
            Candidate::Waiting,
            Decided::Work(TaskId::Process(key(11)), Signal::Default)
        )
    );
}

#[test]
fn should_close_the_previous_turn_when_a_prompt_arrives_and_its_end_never_did() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "cargo test",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.turn_started(5_000);
    let missed = tasks.task(&TaskId::Process(key(10))).unwrap();
    assert_eq!(missed.turn, 1_000);
    tasks.observed(
        &diff(
            vec![process(
                11,
                HARNESS,
                5_500,
                "cargo build",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        5_500,
    );
    tasks.turn_ended(6_000, false);
    assert_eq!(tasks.task(&TaskId::Process(key(11))).unwrap().turn, 5_000);
    assert!(!tasks.in_turn());
}

#[test]
fn should_bind_and_end_a_shell_moved_to_the_background_when_a_prompt_arrived_while_it_ran() {
    let command = "cd /home/user/project && commodore run --needs os=… -- cargo test ladder:: < /dev/null 2>&1 | rg \"test result|FAILED\"";
    let mut tasks = in_turn(0);
    tasks.observed(
        &diff(
            vec![
                process(10, HARNESS, 14_319, command, ProcessOrigin::Runner),
                process(
                    11,
                    10,
                    14_329,
                    "commodore run --needs os=… -- cargo test ladder::",
                    ProcessOrigin::Tool,
                ),
                process(12, 10, 14_329, "rg test result|FAILED", ProcessOrigin::Tool),
            ],
            vec![],
        ),
        15_521,
    );
    tasks.turn_started(259_648);
    tasks.declared(&bash("bmoved", command, 263_063));
    let moved = task(&tasks, "bmoved");
    assert_eq!(moved.pid, Some(key(10)));
    assert_eq!(moved.origin, Origin::Both);
    assert!(tasks.task(&TaskId::Process(key(10))).is_none());
    tasks.observed(&diff(vec![], vec![key(12), key(10)]), 266_925);
    assert_eq!(
        task(&tasks, "bmoved").end,
        Some((266_925, EndReason::Exited))
    );
    tasks.turn_ended(270_000, false);
    assert_eq!(
        tasks.status_candidate(false, true, &none()).0,
        Candidate::Idle
    );
}

#[test]
fn should_not_bind_a_declared_task_to_a_process_left_by_a_turn_that_ended_normally() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.turn_ended(2_000, false);
    tasks.turn_started(10_000);
    tasks.declared(&bash("b1", "npm run dev", 10_500));
    assert_eq!(task(&tasks, "b1").pid, None);
    assert_eq!(tasks.task(&TaskId::Process(key(10))).unwrap().end, None);
}

#[test]
fn should_keep_the_turn_open_when_a_self_wake_arrives_during_a_turn() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_500,
                "cargo test",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_500,
    );
    tasks.turn_resumed(2_000);
    assert!(tasks.in_turn());
    assert!(tasks.tasks().is_empty());
}

#[test]
fn should_make_one_task_per_tree_when_a_runner_and_its_children_outlive_the_turn() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![
                process(
                    10,
                    HARNESS,
                    1_100,
                    "bash -c npm run dev",
                    ProcessOrigin::Runner,
                ),
                process(11, 10, 1_200, "npm run dev", ProcessOrigin::Tool),
                process(12, 11, 1_300, "node vite", ProcessOrigin::Tool),
            ],
            vec![],
        ),
        1_300,
    );
    tasks.turn_ended(4_000, false);
    assert_eq!(tasks.tasks().len(), 1);
    assert_eq!(tasks.tasks()[0].id, TaskId::Process(key(10)));
    tasks.turn_ended(5_000, false);
    assert_eq!(tasks.tasks().len(), 1);
}

#[test]
fn should_bind_at_turn_end_instead_of_making_a_process_task_when_a_declaration_matches() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("b1", "npm run dev", 1_100));
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_150,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_200,
    );
    tasks.turn_ended(4_000, false);
    assert_eq!(tasks.tasks().len(), 1);
    assert_eq!(task(&tasks, "b1").pid, Some(key(10)));
}

#[test]
fn should_merge_the_process_task_when_a_declaration_arrives_after_the_turn_end() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![process(
                10,
                HARNESS,
                1_150,
                "npm run dev",
                ProcessOrigin::Tool,
            )],
            vec![],
        ),
        1_200,
    );
    tasks.turn_ended(2_000, false);
    assert!(tasks.task(&TaskId::Process(key(10))).is_some());
    tasks.declared(&bash("b1", "npm run dev", 1_100));
    assert_eq!(tasks.tasks().len(), 1);
    assert_eq!(task(&tasks, "b1").pid, Some(key(10)));
}

#[test]
fn should_end_every_unseen_observed_process_when_a_full_diff_arrives() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![
                process(10, HARNESS, 1_100, "npm test", ProcessOrigin::Tool),
                process(11, HARNESS, 1_100, "npm run dev", ProcessOrigin::Tool),
            ],
            vec![],
        ),
        1_100,
    );
    tasks.declared(&bash("b1", "npm test", 1_200));
    let full = TreeDiff {
        harness: key(HARNESS),
        full: true,
        more: false,
        started: vec![process(
            11,
            HARNESS,
            1_100,
            "npm run dev",
            ProcessOrigin::Tool,
        )],
        ended: vec![],
        listening: vec![],
    };
    tasks.observed(&full, 7_000);
    let left: Vec<ProcessKey> = tasks.observed_processes().map(|(k, _)| *k).collect();
    assert_eq!(left, vec![key(11)]);
    assert_eq!(task(&tasks, "b1").end, Some((7_000, EndReason::Exited)));
}

#[test]
fn should_treat_the_chunks_of_a_full_diff_as_one_snapshot_when_the_tree_has_more_than_one_chunk() {
    let mut tasks = in_turn(1_000);
    tasks.observed(
        &diff(
            vec![
                process(10, HARNESS, 1_100, "gone", ProcessOrigin::Tool),
                process(200, HARNESS, 1_100, "cargo build", ProcessOrigin::Tool),
            ],
            vec![],
        ),
        1_100,
    );
    tasks.declared(&bash("b1", "cargo build", 1_200));
    assert_eq!(task(&tasks, "b1").pid, Some(key(200)));
    let mut descendants: Vec<Descendant> = (0..64)
        .map(|n| process(100 + n, HARNESS, 1_150, "rustc", ProcessOrigin::Tool))
        .collect();
    let first = TreeDiff {
        full: true,
        more: true,
        ..diff(std::mem::take(&mut descendants), vec![])
    };
    tasks.observed(&first, 7_000);
    assert_eq!(task(&tasks, "b1").end, None);
    assert!(tasks.observed_processes().any(|(key, _)| key.pid == 10));
    let last = TreeDiff {
        full: true,
        more: false,
        ..diff(
            vec![process(
                200,
                HARNESS,
                1_100,
                "cargo build",
                ProcessOrigin::Tool,
            )],
            vec![],
        )
    };
    tasks.observed(&last, 7_000);
    assert_eq!(task(&tasks, "b1").end, None);
    assert_eq!(tasks.observed_processes().count(), 65);
    assert!(!tasks.observed_processes().any(|(key, _)| key.pid == 10));
}

fn bound(command: &str, listening: bool) -> Tasks {
    let mut tasks = in_turn(1_000);
    let mut started = process(10, HARNESS, 1_100, command, ProcessOrigin::Tool);
    started.listening = listening;
    tasks.observed(&diff(vec![started], vec![]), 1_100);
    tasks.declared(&bash("b1", command, 1_200));
    tasks
}

#[test]
fn should_give_work_by_override_when_a_config_work_line_matches_even_if_the_process_listens() {
    let tasks = bound("npm run dev", true);
    let classifier = Classifier {
        server: vec!["npm run dev".into()],
        work: vec!["npm run dev".into()],
    };
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &classifier),
        (Role::Work, Signal::Override)
    );
}

#[test]
fn should_give_service_by_override_when_a_config_server_line_matches() {
    let tasks = bound("make watch", false);
    let classifier = Classifier {
        server: vec!["make watch".into()],
        work: vec![],
    };
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &classifier),
        (Role::Service, Signal::Override)
    );
}

#[test]
fn should_give_the_declared_role_when_the_harness_declares_one_and_the_process_does_not_listen() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared(
        "m",
        TaskKind::Process,
        Some("tail -f log"),
        Some(Role::Work),
        1_000,
    ));
    tasks.declared(&declared(
        "w",
        TaskKind::Process,
        Some("cargo test"),
        Some(Role::Service),
        1_000,
    ));
    assert_eq!(
        tasks.role(task(&tasks, "m"), &none()),
        (Role::Work, Signal::Declared)
    );
    assert_eq!(
        tasks.role(task(&tasks, "w"), &none()),
        (Role::Service, Signal::Declared)
    );
}

#[test]
fn should_give_service_by_listening_when_any_descendant_in_the_tasks_subtree_listens() {
    let mut tasks = bound("./run.sh", false);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Work, Signal::Default)
    );
    tasks.observed(
        &diff(
            vec![
                process(11, 10, 1_300, "sh", ProcessOrigin::Tool),
                process(12, 11, 1_400, "server", ProcessOrigin::Tool),
                process(20, HARNESS, 1_400, "other", ProcessOrigin::Tool),
            ],
            vec![],
        ),
        1_400,
    );
    let listening = TreeDiff {
        listening: vec![key(20)],
        ..diff(vec![], vec![])
    };
    tasks.observed(&listening, 1_500);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Work, Signal::Default)
    );
    let listening = TreeDiff {
        listening: vec![key(12)],
        ..diff(vec![], vec![])
    };
    tasks.observed(&listening, 1_600);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Service, Signal::Listening)
    );
}

#[test]
fn should_give_service_by_classifier_when_a_default_server_pattern_matches() {
    let tasks = bound("npm run dev", false);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Service, Signal::Classifier)
    );
}

#[test]
fn should_keep_work_when_another_turn_started_while_the_task_ran() {
    let mut tasks = bound("cargo test", false);
    tasks.turn_ended(2_000, false);
    tasks.turn_started(3_000);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Work, Signal::Default)
    );
}

#[test]
fn should_keep_work_when_many_turns_start_while_the_task_runs() {
    let mut tasks = bound("cargo test", false);
    for turn in 0..6 {
        tasks.turn_ended(2_000 + turn * 1_000, false);
        tasks.turn_started(2_500 + turn * 1_000);
        tasks.turn_resumed(2_600 + turn * 1_000);
        let role = tasks.role(task(&tasks, "b1"), &none());
        assert_eq!(role, (Role::Work, Signal::Default), "turn {turn}");
    }
}

#[test]
fn should_keep_service_by_listening_when_the_process_ends_after_it_listened() {
    let mut tasks = bound("./run.sh", true);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Service, Signal::Listening)
    );
    tasks.observed(&diff(vec![], vec![key(10)]), 3_000);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Service, Signal::Listening)
    );
}

#[test]
fn should_keep_a_running_work_task_when_the_session_wakes_itself_after_another_task_ends() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("build", "cargo build", 1_100));
    tasks.declared(&bash("test", "cargo test", 1_200));
    tasks.turn_ended(2_000, false);
    tasks.ended(&id("build"), EndReason::Exited, 3_000);
    tasks.turn_resumed(3_100);
    tasks.turn_ended(3_500, false);
    assert_eq!(
        tasks.role(task(&tasks, "test"), &none()),
        (Role::Work, Signal::Default)
    );
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (
            Candidate::Waiting,
            Decided::Work(id("test"), Signal::Default)
        )
    );
}

#[test]
fn should_keep_a_running_work_task_when_a_background_notification_resumes_the_root_session() {
    let mut board = board();
    board.apply(hook(Action::RunStart, "s", 1_000));
    board.apply(started("s", "a", 1_100));
    board.apply(hook(Action::RunEnd, "s", 2_000));
    let EventKind::Hook(resume) = hook(Action::AttentionClear, "s", 3_000).kind else {
        unreachable!()
    };
    let resume = Hook {
        correlation: Some("toolu_1".into()),
        tool: Some("Bash".into()),
        ..resume
    };
    board.apply(Event {
        at: 3_000,
        kind: EventKind::Hook(resume),
    });
    assert!(tasks_of(&board).in_turn());
    assert_eq!(task(tasks_of(&board), "a").end, None);
}

#[test]
fn should_give_work_by_default_when_no_signal_decides() {
    let tasks = bound("cargo test", false);
    assert_eq!(
        tasks.role(task(&tasks, "b1"), &none()),
        (Role::Work, Signal::Default)
    );
}

#[test]
fn should_give_work_by_kind_when_the_task_is_an_agent_or_external() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared(
        "a",
        TaskKind::Agent,
        Some("npm run dev"),
        Some(Role::Service),
        1_000,
    ));
    tasks.declared(&declared("e", TaskKind::External, None, None, 1_000));
    let classifier = Classifier {
        server: vec!["npm run dev".into()],
        work: vec![],
    };
    assert_eq!(
        tasks.role(task(&tasks, "a"), &classifier),
        (Role::Work, Signal::Kind)
    );
    assert_eq!(
        tasks.role(task(&tasks, "e"), &classifier),
        (Role::Work, Signal::Kind)
    );
}

#[test]
fn should_give_the_declared_role_when_an_external_task_declares_one() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared(
        "m",
        TaskKind::External,
        None,
        Some(Role::Service),
        1_000,
    ));
    assert_eq!(
        tasks.role(task(&tasks, "m"), &none()),
        (Role::Service, Signal::Declared)
    );
}

#[test]
fn should_return_working_when_the_session_is_in_a_turn() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared("a", TaskKind::Agent, None, None, 1_000));
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (Candidate::Working, Decided::Turn)
    );
}

#[test]
fn should_return_attention_when_asking_during_a_turn() {
    let tasks = in_turn(1_000);
    assert_eq!(
        tasks.status_candidate(true, true, &none()),
        (Candidate::Attention, Decided::Asking)
    );
}

#[test]
fn should_return_attention_when_asking_between_turns() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared("a", TaskKind::Agent, None, None, 1_000));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(true, true, &none()),
        (Candidate::Attention, Decided::Asking)
    );
}

#[test]
fn should_return_delegating_when_an_agent_task_is_open_between_turns() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("p", "cargo test", 1_000));
    tasks.declared(&declared("a", TaskKind::Agent, None, None, 1_000));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(false, false, &none()),
        (Candidate::Delegating, Decided::Agent(id("a")))
    );
    tasks.ended(&id("a"), EndReason::Exited, 3_000);
    assert_eq!(
        tasks.status_candidate(false, false, &none()),
        (Candidate::Idle, Decided::NoWake(id("p")))
    );
    tasks.ended(&id("p"), EndReason::Exited, 3_000);
    assert_eq!(
        tasks.status_candidate(false, false, &none()),
        (Candidate::Idle, Decided::NoTasks)
    );
}

#[test]
fn should_return_waiting_when_a_work_process_task_is_open_and_the_harness_wakes() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("p", "cargo test", 1_000));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (Candidate::Waiting, Decided::Work(id("p"), Signal::Default))
    );
}

#[test]
fn should_return_scheduled_when_only_a_timer_task_is_open_and_the_harness_wakes() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("t", "sleep 600", 1_000));
    tasks.turn_ended(2_000, false);
    tasks.turn_started(3_000);
    tasks.turn_ended(4_000, false);
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (Candidate::Scheduled, Decided::Timer(id("t")))
    );
}

#[test]
fn should_return_waiting_when_a_work_task_and_a_timer_are_both_open() {
    for order in [["t", "p"], ["p", "t"]] {
        let mut tasks = in_turn(1_000);
        for name in order {
            if name == "t" {
                tasks.declared(&declared("t", TaskKind::Timer, Some("wake"), None, 1_000));
            } else {
                tasks.declared(&bash("p", "cargo test", 1_000));
            }
        }
        tasks.turn_ended(2_000, false);
        assert_eq!(
            tasks.status_candidate(false, true, &none()),
            (Candidate::Waiting, Decided::Work(id("p"), Signal::Default)),
            "{order:?}"
        );
    }
}

#[test]
fn should_return_idle_when_only_a_service_task_is_open() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared(
        "s",
        TaskKind::Process,
        Some("npm run dev"),
        Some(Role::Service),
        1_000,
    ));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (Candidate::Idle, Decided::NoWork)
    );
}

#[test]
fn should_return_scheduled_when_a_timer_and_a_service_are_open() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared(
        "s",
        TaskKind::Process,
        Some("npm run dev"),
        Some(Role::Service),
        1_000,
    ));
    tasks.declared(&declared("t", TaskKind::Timer, Some("wake"), None, 1_000));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (Candidate::Scheduled, Decided::Timer(id("t")))
    );
}

#[test]
fn should_return_idle_when_only_a_timer_is_open_and_the_harness_does_not_wake() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&declared("t", TaskKind::Timer, Some("wake"), None, 1_000));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(false, false, &none()),
        (Candidate::Idle, Decided::NoWake(id("t")))
    );
}

#[test]
fn should_return_idle_when_a_work_task_is_open_and_the_harness_does_not_wake() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("p", "cargo test", 1_000));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(false, false, &none()),
        (Candidate::Idle, Decided::NoWake(id("p")))
    );
}

#[test]
fn should_return_idle_when_only_service_tasks_are_open() {
    let mut tasks = in_turn(1_000);
    tasks.declared(&bash("dev", "npm run dev", 1_000));
    tasks.declared(&declared(
        "m",
        TaskKind::Process,
        Some("watch"),
        Some(Role::Service),
        1_000,
    ));
    tasks.turn_ended(2_000, false);
    assert_eq!(
        tasks.status_candidate(false, true, &none()),
        (Candidate::Idle, Decided::NoWork)
    );
}

const AGENT: i32 = 42;

fn agent_key() -> ProcessKey {
    key(AGENT)
}

fn board() -> Switchboard {
    common::default_config();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid: AGENT,
            ppid: 1,
            tty: 1,
            harness: Harness::Claude,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        }),
    });
    board
}

fn hook(action: Action, session: &str, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(agent_key().into()),
            session: session.into(),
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

fn started(session: &str, name: &str, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::TaskStarted(TaskDeclared {
            session: session.into(),
            ..declared(name, TaskKind::Process, Some("cargo test"), None, at)
        }),
    }
}

fn tasks_of(board: &Switchboard) -> &Tasks {
    &board.agents().next().unwrap().spans.tasks
}

#[test]
fn should_end_open_tasks_as_owner_gone_when_the_session_closes() {
    let mut board = board();
    board.apply(hook(Action::RunStart, "s", 1_000));
    board.apply(started("s", "a", 1_100));
    assert_eq!(task(tasks_of(&board), "a").end, None);
    board.apply(hook(Action::SessionEnd, "s", 2_000));
    assert_eq!(
        task(tasks_of(&board), "a").end,
        Some((2_000, EndReason::OwnerGone))
    );
}

#[test]
fn should_end_open_tasks_as_owner_gone_when_the_agent_process_dies() {
    let mut board = board();
    board.apply(hook(Action::RunStart, "s", 1_000));
    board.apply(started("s", "a", 1_100));
    board.apply(Event {
        at: 3_000,
        kind: EventKind::ProcessDeath(agent_key()),
    });
    assert_eq!(
        task(tasks_of(&board), "a").end,
        Some((3_000, EndReason::OwnerGone))
    );
}

#[test]
fn should_end_the_old_sessions_tasks_as_owner_gone_when_the_agent_rebinds_to_a_new_session() {
    let mut board = board();
    board.apply(hook(Action::RunStart, "s1", 1_000));
    board.apply(started("s1", "a", 1_100));
    board.apply(hook(Action::RunEnd, "s1", 1_500));
    board.apply(hook(Action::RunStart, "s2", 5_000));
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.session.as_deref(), Some("s2"));
    let (session, old) = &agent.previous[0];
    assert_eq!(session, "s1");
    assert_eq!(
        old.tasks.task(&id("a")).unwrap().end,
        Some((5_000, EndReason::OwnerGone))
    );
    assert!(agent.spans.tasks.tasks().is_empty());
    board.apply(started("s1", "late", 6_000));
    assert!(
        board
            .agents()
            .next()
            .unwrap()
            .spans
            .tasks
            .tasks()
            .is_empty()
    );
}

#[test]
fn should_keep_the_observed_processes_when_the_agent_rebinds_to_a_new_session() {
    let mut board = board();
    board.apply(hook(Action::RunStart, "s1", 1_000));
    let tree = TreeDiff {
        harness: agent_key(),
        full: true,
        more: false,
        started: vec![process(
            50,
            AGENT,
            1_100,
            "npm run dev",
            ProcessOrigin::Tool,
        )],
        ended: vec![],
        listening: vec![],
    };
    board.apply(Event {
        at: 1_100,
        kind: EventKind::ProcessTreeObserved(tree),
    });
    board.apply(hook(Action::RunEnd, "s1", 1_500));
    board.apply(hook(Action::RunStart, "s2", 5_000));
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.session.as_deref(), Some("s2"));
    let kept: Vec<ProcessKey> = agent
        .spans
        .tasks
        .observed_processes()
        .map(|(key, _)| *key)
        .collect();
    assert_eq!(kept, vec![key(50)]);
    let ended = TreeDiff {
        full: false,
        more: false,
        started: vec![],
        ended: vec![key(50)],
        listening: vec![],
        harness: agent_key(),
    };
    board.apply(Event {
        at: 6_000,
        kind: EventKind::ProcessTreeObserved(ended),
    });
    assert_eq!(tasks_of(&board).observed_processes().count(), 0);
}

#[test]
fn should_track_turns_when_root_hooks_start_and_end_runs() {
    let mut board = board();
    board.apply(hook(Action::RunStart, "s", 1_000));
    assert!(tasks_of(&board).in_turn());
    board.apply(hook(Action::RunEnd, "s", 2_000));
    assert!(!tasks_of(&board).in_turn());
    board.apply(hook(Action::RunLimited, "s", 2_500));
    board.apply(hook(Action::RunStart, "s", 3_000));
    board.apply(hook(Action::RunFailed, "s", 4_000));
    assert!(!tasks_of(&board).in_turn());
}

#[test]
fn should_drop_task_events_when_no_agent_holds_the_session() {
    let mut board = board();
    assert!(!board.apply(started("nobody", "a", 1_000)));
    board.apply(hook(Action::RunStart, "s", 2_000));
    assert!(tasks_of(&board).tasks().is_empty());
}

#[test]
fn should_follow_the_tasks_when_task_and_tree_events_are_applied() {
    let mut board = board();
    board.apply(hook(Action::RunStart, "s", 1_000));
    board.apply(started("s", "a", 1_100));
    board.apply(hook(Action::RunEnd, "s", 9_000));
    let status = |board: &Switchboard| board.agents().next().unwrap().spans.status();
    assert_eq!(status(&board), switchboard::model::status::Status::Waiting);
    assert!(board.apply(Event {
        at: 9_500,
        kind: EventKind::TaskEnded {
            key: None,
            session: "s".into(),
            id: id("a"),
            reason: EndReason::Exited
        }
    }));
    assert_eq!(status(&board), switchboard::model::status::Status::Idle);
}

#[test]
fn should_trim_redact_and_clip_a_command_when_preparing_it_for_binding() {
    let command = switchboard::transcript::task_command("  API_TOKEN=abc123 npm test  ");
    assert_eq!(command, "API_TOKEN=… npm test");
    assert_eq!(
        switchboard::transcript::task_command(&"x".repeat(1_000))
            .chars()
            .count(),
        300
    );
    assert_eq!(switchboard::transcript::task_command("   "), "");
}
