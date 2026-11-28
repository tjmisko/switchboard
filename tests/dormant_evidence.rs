use switchboard::model::events::{Action, Background, Hook};
use switchboard::model::spans::Spans;
use switchboard::model::status::Status;

const T: i64 = 1_800_000_000_000;

fn stop(background: Background) -> Hook {
    Hook {
        key: None,
        session: "s".into(),
        writer: String::new(),
        correlation: None,
        action: Action::RunEnd,
        user_input: false,
        label: None,
        tool: None,
        hint: false,
        background,
        model: None,
        provider: None,
        agent_type: None,
    }
}

fn stopped(background: Background) -> Spans {
    let mut spans = Spans::default();
    spans.apply(&Hook { action: Action::RunStart, ..stop(Background::None) }, T);
    spans.apply(&stop(background), T + 1000);
    spans
}

fn at(spans: &mut Spans, now: i64) -> Status {
    spans.expire(now);
    assert_eq!(spans.explain().status, spans.status_underlying());
    spans.status_underlying()
}

fn projected(spans: &mut Spans, end: Option<i64>) -> Vec<(i64, Option<i64>, u8)> {
    spans.project(0, end, i64::MAX);
    spans.settled.iter().chain(&spans.hot).map(|r| (r.start, r.end, r.status as u8)).collect()
}

#[test]
fn should_be_delegating_at_59_seconds_when_a_shell_only_stop_has_no_open_wait() {
    let mut spans = stopped(Background::Shell);
    assert_eq!(at(&mut spans, T + 1000 + 59_000), Status::Delegating);
}

#[test]
fn should_be_idle_at_61_seconds_when_a_shell_only_stop_has_no_open_wait() {
    let mut spans = stopped(Background::Shell);
    assert_eq!(at(&mut spans, T + 1000 + 61_000), Status::Idle);
}

#[test]
fn should_report_a_change_when_the_grace_passes_on_a_tick() {
    let mut spans = stopped(Background::Shell);
    assert!(!spans.expire(T + 1000 + 59_000));
    assert!(spans.expire(T + 1000 + 61_000));
    assert!(!spans.expire(T + 1000 + 62_000));
}

#[test]
fn should_stay_delegating_past_grace_when_a_tool_wait_is_open() {
    let mut spans = stopped(Background::Shell);
    spans.observe_wait("child", T + 30_000, None);
    assert_eq!(at(&mut spans, T + 1000 + 90_000), Status::Delegating);
}

#[test]
fn should_go_idle_when_the_last_tool_wait_closes_after_grace() {
    let mut spans = stopped(Background::Shell);
    spans.observe_wait("child", T + 30_000, None);
    assert_eq!(at(&mut spans, T + 1000 + 90_000), Status::Delegating);
    spans.observe_wait("child", T + 30_000, Some(T + 100_000));
    assert_eq!(at(&mut spans, T + 1000 + 100_000), Status::Idle);
}

#[test]
fn should_stay_delegating_without_evidence_when_the_stop_is_firm() {
    let mut spans = stopped(Background::Firm);
    assert_eq!(at(&mut spans, T + 1000 + 3 * 3_600_000), Status::Delegating);
}

#[test]
fn should_not_count_a_closed_wait_when_the_grace_has_passed() {
    let mut spans = stopped(Background::Shell);
    spans.observe_wait("", T + 2000, Some(T + 10_000));
    assert_eq!(at(&mut spans, T + 1000 + 61_000), Status::Idle);
}

#[test]
fn should_treat_a_shell_span_as_firm_when_a_later_stop_lists_firm_work() {
    let mut spans = stopped(Background::Shell);
    spans.apply(&stop(Background::Firm), T + 5000);
    assert_eq!(at(&mut spans, T + 1000 + 3_600_000), Status::Delegating);
}

#[test]
fn should_project_delegating_for_60_seconds_when_a_shell_only_stop_runs_over_an_hour() {
    let mut spans = stopped(Background::Shell);
    let end = T + 1000 + 3_600_000 + 5000;
    spans.expire(end);
    assert_eq!(
        projected(&mut spans, Some(end)),
        vec![
            (0, Some(T), 0),
            (T, Some(T + 1000), 1),
            (T + 1000, Some(T + 61_000), 4),
            (T + 61_000, Some(end), 2),
        ]
    );
}

#[test]
fn should_project_delegating_through_a_wait_when_it_outlasts_the_grace() {
    let mut spans = stopped(Background::Shell);
    spans.observe_wait("child", T + 30_000, Some(T + 100_000));
    let end = T + 200_000;
    spans.expire(end);
    assert_eq!(
        projected(&mut spans, Some(end)),
        vec![
            (0, Some(T), 0),
            (T, Some(T + 1000), 1),
            (T + 1000, Some(T + 100_000), 4),
            (T + 100_000, Some(end), 2),
        ]
    );
}

#[test]
fn should_project_a_firm_stop_as_delegating_until_the_end_when_nothing_else_is_open() {
    let mut spans = stopped(Background::Firm);
    let end = T + 3_600_000;
    spans.expire(end);
    assert_eq!(
        projected(&mut spans, Some(end)),
        vec![(0, Some(T), 0), (T, Some(T + 1000), 1), (T + 1000, Some(end), 4)]
    );
}

#[test]
fn should_not_project_a_future_grace_edge_when_the_stop_is_open_and_recent() {
    let mut spans = stopped(Background::Shell);
    spans.expire(T + 10_000);
    assert_eq!(
        projected(&mut spans, None),
        vec![(0, Some(T), 0), (T, Some(T + 1000), 1), (T + 1000, None, 4)]
    );
}
