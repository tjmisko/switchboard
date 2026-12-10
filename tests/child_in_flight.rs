use switchboard::{
    model::bursts::{Entry, Mark, Segments},
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
    model::spans::Spans,
    model::status::Status,
    process::ProcessKey,
    transcript::{Writer, segment_events},
    wire,
};

const KEY: ProcessKey = ProcessKey {
    pid: 42,
    starttime: 7,
    boot: 1,
};
const MIN: i64 = 60_000;

fn child(last: i64, end: Option<i64>, in_flight: bool) -> ChildObservation {
    ChildObservation {
        key: KEY.into(),
        session: "session".into(),
        id: "kid".into(),
        label: "implementer".into(),
        start: 0,
        last_activity: last * MIN,
        end: end.map(|end| end * MIN),
        blocking: false,
        in_flight,
        kind: switchboard::model::events::ChildKind::Plain,
    }
}

fn root_hook(action: Action) -> Hook {
    Hook {
        key: Some(KEY.into()),
        session: "session".into(),
        writer: "".into(),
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

fn lead_with_child(in_flight: bool) -> Spans {
    let mut spans = Spans::default();
    spans.apply(&root_hook(Action::RunStart), 0);
    spans.apply(&root_hook(Action::RunEnd), MIN / 2);
    spans.observe(child(1, None, in_flight));
    spans
}

fn open_kid_spans(spans: &Spans) -> usize {
    spans
        .activity
        .iter()
        .filter(|s| s.writer == "kid" && s.end.is_none())
        .count()
}

#[test]
fn should_keep_the_lead_delegating_when_a_subagent_has_been_mid_request_for_three_minutes() {
    let mut spans = lead_with_child(true);
    spans.expire(4 * MIN);
    assert_eq!(open_kid_spans(&spans), 1);
    assert_eq!(spans.live_children(), 1);
    assert_eq!(spans.status(), Status::Delegating);
}

#[test]
fn should_end_the_childs_activity_when_the_request_ended_and_two_minutes_passed() {
    let mut spans = lead_with_child(true);
    spans.observe(child(2, None, false));
    spans.expire(4 * MIN + 1);
    assert_eq!(open_kid_spans(&spans), 0);
    assert_eq!(spans.live_children(), 0);
    assert_ne!(spans.status(), Status::Delegating);
}

#[test]
fn should_end_the_childs_activity_when_it_was_never_in_flight() {
    let mut spans = lead_with_child(false);
    spans.expire(4 * MIN);
    assert_eq!(open_kid_spans(&spans), 0);
}

#[test]
fn should_stop_exempting_a_child_after_thirty_minutes_in_flight() {
    let mut spans = lead_with_child(true);
    spans.expire(30 * MIN);
    assert_eq!(open_kid_spans(&spans), 1);
    spans.expire(31 * MIN + 1);
    assert_eq!(open_kid_spans(&spans), 0);
    assert_eq!(spans.live_children(), 0);
}

#[test]
fn should_not_keep_a_child_alive_when_the_lead_session_ended_while_it_was_in_flight() {
    let mut spans = lead_with_child(true);
    spans.expire(4 * MIN);
    spans.close_session(5 * MIN);
    assert_eq!(open_kid_spans(&spans), 0);
    assert_eq!(spans.live_children(), 0);
    spans.expire(6 * MIN);
    assert_eq!(open_kid_spans(&spans), 0);
}

#[test]
fn should_accept_a_repeat_observation_when_only_in_flight_changed() {
    let mut spans = Spans::default();
    assert!(spans.observe(child(1, None, true)));
    assert!(!spans.observe(child(1, None, true)));
    assert!(spans.observe(child(1, None, false)));
    assert!(spans.observe(child(1, None, true)));
}

fn entry(minutes: i64, mark: Mark) -> Entry {
    Entry {
        at: minutes * MIN,
        mark,
    }
}

fn observed(events: &[Event]) -> Vec<(Option<i64>, bool)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ChildObserved(c) => Some((c.end, c.in_flight)),
            _ => None,
        })
        .collect()
}

fn step(entries: &[Entry], previous: &Segments, now: i64) -> (Segments, Vec<(Option<i64>, bool)>) {
    let writer = Writer {
        key: KEY.into(),
        session: "session",
        id: "kid",
        label: Some("implementer"),
    };
    let (next, events) = segment_events(entries, previous, &writer, now * MIN);
    (next, observed(&events))
}

#[test]
fn should_flag_the_open_burst_in_flight_when_its_last_mark_is_a_model_request() {
    let entries = [entry(0, Mark::Inbound), entry(1, Mark::Model)];
    let (_, events) = step(&entries, &Segments::default(), 4);
    assert_eq!(events, vec![(None, true)]);
}

#[test]
fn should_not_flag_the_burst_in_flight_when_a_tool_call_is_open() {
    let entries = [
        entry(0, Mark::Inbound),
        entry(
            1,
            Mark::ToolUse {
                id: "toolu_a".into(),
                bash: false,
                last: false,
            },
        ),
        entry(1, Mark::Model),
    ];
    let (_, events) = step(&entries, &Segments::default(), 4);
    assert_eq!(events, vec![(None, false)]);
}

#[test]
fn should_not_flag_a_closed_burst_in_flight() {
    let entries = [
        entry(0, Mark::Inbound),
        entry(1, Mark::Model),
        entry(2, Mark::TurnEnd),
    ];
    let (_, events) = step(&entries, &Segments::default(), 20);
    assert_eq!(events, vec![(Some(2 * MIN), false)]);
}

#[test]
fn should_resend_the_observation_each_time_in_flight_flips_without_new_activity() {
    let mut entries = vec![entry(0, Mark::Inbound), entry(1, Mark::Model)];
    let (first, sent) = step(&entries, &Segments::default(), 2);
    assert_eq!(sent, vec![(None, true)]);
    let (_, quiet) = step(&entries, &first, 3);
    assert!(quiet.is_empty());

    entries.push(entry(1, Mark::Inbound));
    let (second, sent) = step(&entries, &first, 3);
    assert_eq!(first.last, second.last);
    assert_eq!(sent, vec![(None, false)]);

    entries.push(entry(1, Mark::Model));
    let (_, sent) = step(&entries, &second, 3);
    assert_eq!(sent, vec![(None, true)]);
}

fn encoded(c: ChildObservation) -> Vec<u8> {
    wire::encode(&Event {
        at: 5,
        kind: EventKind::ChildObserved(c),
    })
    .unwrap()
}

fn decoded(bytes: &[u8]) -> ChildObservation {
    match wire::decode(bytes).unwrap().kind {
        EventKind::ChildObserved(c) => c,
        _ => panic!("not a child observation"),
    }
}

#[test]
fn should_decode_an_old_child_observation_as_not_in_flight() {
    let old = encoded(child(2, None, false));
    assert!(!decoded(&old).in_flight);
}

#[test]
fn should_round_trip_in_flight_when_the_child_is_mid_request() {
    let bytes = encoded(child(2, None, true));
    assert!(decoded(&bytes).in_flight);
    assert!(bytes.len() > encoded(child(2, None, false)).len());
}
