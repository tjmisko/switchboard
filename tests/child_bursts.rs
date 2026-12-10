use switchboard::{
    model::events::{Action, ChildObservation, Hook},
    model::spans::Spans,
    process::ProcessKey,
};

const KEY: ProcessKey = ProcessKey {
    pid: 42,
    starttime: 7,
    boot: 0,
};
const MIN: i64 = 60_000;

fn burst(start: i64, last: i64, end: Option<i64>) -> ChildObservation {
    ChildObservation {
        key: KEY.into(),
        session: "session".into(),
        id: "kid".into(),
        label: "implementer".into(),
        start: start * MIN,
        last_activity: last * MIN,
        end: end.map(|end| end * MIN),
        blocking: false,
        in_flight: false,
        kind: switchboard::model::events::ChildKind::Plain,
    }
}

fn kid_spans(spans: &Spans) -> Vec<(i64, Option<i64>)> {
    let mut out: Vec<_> = spans
        .activity
        .iter()
        .filter(|s| s.writer == "kid")
        .map(|s| (s.start / MIN, s.end.map(|end| end / MIN)))
        .collect();
    out.sort();
    out
}

fn tool_hook(at_writer: &str) -> Hook {
    Hook {
        key: Some(KEY.into()),
        session: "session".into(),
        writer: at_writer.into(),
        correlation: Some("toolu_x".into()),
        action: Action::ToolStart,
        user_input: false,
        label: None,
        tool: Some("Bash".into()),
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

#[test]
fn should_open_a_second_span_when_a_finished_subagent_is_resumed_hours_later() {
    let mut spans = Spans::default();
    spans.observe(burst(0, 12, Some(12)));
    spans.observe(burst(195, 196, None));
    assert_eq!(kid_spans(&spans), vec![(0, Some(12)), (195, None)]);
}

#[test]
fn should_record_each_burst_as_its_own_closed_span_when_both_finish() {
    let mut spans = Spans::default();
    spans.observe(burst(0, 12, Some(12)));
    spans.observe(burst(195, 201, Some(201)));
    let closed: Vec<_> = spans
        .closed
        .iter()
        .map(|(_, _, start, end)| (start / MIN, end / MIN))
        .collect();
    assert_eq!(closed, vec![(0, 12), (195, 201)]);
}

#[test]
fn should_extend_the_same_span_when_an_open_burst_is_observed_again() {
    let mut spans = Spans::default();
    spans.observe(burst(0, 5, None));
    spans.observe(burst(0, 9, None));
    spans.observe(burst(0, 14, Some(14)));
    assert_eq!(kid_spans(&spans), vec![(0, Some(14))]);
}

#[test]
fn should_close_the_open_span_at_the_burst_end_when_the_split_arrives_with_the_next_burst() {
    let mut spans = Spans::default();
    spans.observe(burst(0, 10, None));
    spans.observe(burst(0, 12, Some(12)));
    spans.observe(burst(200, 201, None));
    assert_eq!(kid_spans(&spans), vec![(0, Some(12)), (200, None)]);
}

#[test]
fn should_not_reopen_an_old_burst_when_the_subagent_fires_a_hook_hours_later() {
    let mut spans = Spans::default();
    spans.observe(burst(0, 12, Some(12)));
    spans.heartbeat("kid", 13 * MIN);
    spans.apply(&tool_hook("kid"), 195 * MIN);
    spans.heartbeat("kid", 195 * MIN);
    assert_eq!(kid_spans(&spans), vec![(0, Some(12))]);
}

#[test]
fn should_reopen_the_latest_burst_when_a_hook_lands_inside_its_expiry_tail() {
    let mut spans = Spans::default();
    spans.observe(burst(0, 10, None));
    spans.expire(13 * MIN);
    assert_eq!(kid_spans(&spans), vec![(0, Some(12))]);
    spans.heartbeat("kid", 13 * MIN);
    assert_eq!(kid_spans(&spans), vec![(0, None)]);
}

#[test]
fn should_merge_a_closing_wait_into_its_open_wait_when_the_result_arrives() {
    let mut spans = Spans::default();
    assert!(spans.observe_wait("kid", MIN, None));
    assert!(spans.observe_wait("kid", MIN, Some(11 * MIN)));
    assert!(!spans.observe_wait("kid", MIN, Some(11 * MIN)));
    assert_eq!(spans.tool_waits.len(), 1);
    assert_eq!(spans.tool_waits[0].end, Some(11 * MIN));
    assert_eq!(spans.closed_waits, vec![("kid".to_string(), MIN, 11 * MIN)]);
}

#[test]
fn should_keep_waits_apart_when_they_belong_to_different_writers() {
    let mut spans = Spans::default();
    spans.observe_wait("", MIN, Some(5 * MIN));
    spans.observe_wait("kid", 2 * MIN, Some(6 * MIN));
    assert_eq!(spans.tool_waits.len(), 2);
}

#[test]
fn should_close_open_waits_at_session_close_when_no_result_ever_arrived() {
    let mut spans = Spans::default();
    spans.observe_wait("", MIN, None);
    spans.close(20 * MIN);
    assert_eq!(spans.tool_waits[0].end, Some(20 * MIN));
    assert_eq!(spans.closed_waits, vec![(String::new(), MIN, 20 * MIN)]);
}

#[test]
fn should_cap_an_open_wait_at_two_hours_when_it_never_finishes() {
    let mut spans = Spans::default();
    spans.observe_wait("", MIN, None);
    spans.expire(119 * MIN);
    assert_eq!(spans.tool_waits[0].end, None);
    spans.expire(200 * MIN);
    assert_eq!(spans.tool_waits[0].end, Some(121 * MIN));
}
