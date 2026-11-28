use switchboard::model::events::{Action, Hook, TaskDeclared};
use switchboard::model::spans::Spans;
use switchboard::model::status::Status;
use switchboard::model::tasks::{TASK_EXPIRE_MS, TaskId, TaskKind};

const T: i64 = 1_800_000_000_000;

fn hook(action: Action) -> Hook {
    Hook {
        key: None,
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
    }
}

fn task(id: &str, kind: TaskKind, command: Option<&str>) -> TaskDeclared {
    TaskDeclared {
        key: None,
        session: "s".into(),
        id: TaskId::Harness(id.into()),
        kind,
        command: command.map(str::to_owned),
        role: None,
        start: T + 1000,
    }
}

fn shell() -> TaskDeclared {
    task("b1", TaskKind::Process, Some("cargo test"))
}

fn stopped(listed: &[TaskDeclared]) -> Spans {
    let mut spans = Spans::new(true);
    spans.apply(&hook(Action::RunStart), T);
    spans.apply(&hook(Action::RunEnd), T + 1000);
    spans.tasks.snapshot(listed, T + 1000);
    spans
}

fn at(spans: &mut Spans, now: i64) -> Status {
    spans.expire(now);
    assert_eq!(spans.explain().status, spans.status_underlying());
    spans.status_underlying()
}

fn projected(spans: &mut Spans, end: Option<i64>) -> Vec<(i64, Option<i64>, u8)> {
    spans.project(0, end, i64::MAX);
    spans
        .settled
        .iter()
        .chain(&spans.hot)
        .map(|r| (r.start, r.end, r.status as u8))
        .collect()
}

#[test]
fn should_be_waiting_at_59_and_61_seconds_when_a_shell_is_listed_at_the_stop() {
    let mut spans = stopped(&[shell()]);
    assert_eq!(at(&mut spans, T + 1000 + 59_000), Status::Waiting);
    assert_eq!(at(&mut spans, T + 1000 + 61_000), Status::Waiting);
}

#[test]
fn should_report_no_change_when_time_passes_on_a_tick_and_a_shell_is_listed() {
    let mut spans = stopped(&[shell()]);
    assert!(!spans.expire(T + 1000 + 59_000));
    assert!(!spans.expire(T + 1000 + 61_000));
    assert!(!spans.expire(T + 1000 + 62_000));
}

#[test]
fn should_stay_waiting_when_a_tool_wait_opens_and_closes_beside_a_listed_shell() {
    let mut spans = stopped(&[shell()]);
    spans.observe_wait("child", T + 30_000, None);
    assert_eq!(at(&mut spans, T + 1000 + 90_000), Status::Waiting);
    spans.observe_wait("child", T + 30_000, Some(T + 100_000));
    assert_eq!(at(&mut spans, T + 1000 + 100_000), Status::Waiting);
}

#[test]
fn should_go_idle_when_the_next_snapshot_omits_the_shell() {
    let mut spans = stopped(&[shell()]);
    assert_eq!(at(&mut spans, T + 5000), Status::Waiting);
    spans.tasks.snapshot(&[], T + 6000);
    assert_eq!(at(&mut spans, T + 7000), Status::Idle);
}

#[test]
fn should_stay_delegating_until_expiry_when_a_subagent_was_declared_by_a_tool_result() {
    let mut spans = stopped(&[]);
    spans.tasks.declared(&task("a1", TaskKind::Agent, None));
    assert_eq!(at(&mut spans, T + 1000 + 3_600_000), Status::Delegating);
    spans.tasks.expire(T + 1000 + TASK_EXPIRE_MS + 1);
    assert_eq!(at(&mut spans, T + 1000 + TASK_EXPIRE_MS + 1), Status::Idle);
}

#[test]
fn should_stay_idle_when_a_subagent_is_only_listed_by_a_stop_snapshot() {
    let mut spans = stopped(&[task("t1", TaskKind::Agent, None)]);
    assert_eq!(at(&mut spans, T + 1000 + 3 * 3_600_000), Status::Idle);
    assert_eq!(spans.tasks.tasks().len(), 1);
}

#[test]
fn should_project_waiting_until_the_end_when_a_shell_stays_listed() {
    let mut spans = stopped(&[shell()]);
    let end = T + 1000 + 3_600_000 + 5000;
    spans.expire(end);
    assert_eq!(
        projected(&mut spans, Some(end)),
        vec![
            (0, Some(T), 0),
            (T, Some(T + 1000), 1),
            (T + 1000, Some(end), 7)
        ]
    );
}

#[test]
fn should_project_waiting_only_until_the_shell_is_withdrawn() {
    let mut spans = stopped(&[shell()]);
    spans.tasks.snapshot(&[], T + 100_000);
    let end = T + 200_000;
    spans.expire(end);
    assert_eq!(
        projected(&mut spans, Some(end)),
        vec![
            (0, Some(T), 0),
            (T, Some(T + 1000), 1),
            (T + 1000, Some(T + 100_000), 7),
            (T + 100_000, Some(end), 2),
        ]
    );
}

#[test]
fn should_project_delegating_until_the_end_when_a_declared_subagent_is_open() {
    let mut spans = stopped(&[]);
    spans.tasks.declared(&task("a1", TaskKind::Agent, None));
    let end = T + 3_600_000;
    spans.expire(end);
    assert_eq!(
        projected(&mut spans, Some(end)),
        vec![
            (0, Some(T), 0),
            (T, Some(T + 1000), 1),
            (T + 1000, Some(end), 4)
        ]
    );
}

#[test]
fn should_project_the_open_stop_as_waiting_without_an_end() {
    let mut spans = stopped(&[shell()]);
    spans.expire(T + 10_000);
    assert_eq!(
        projected(&mut spans, None),
        vec![(0, Some(T), 0), (T, Some(T + 1000), 1), (T + 1000, None, 7)]
    );
}
