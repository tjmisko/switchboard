use switchboard::{
    Event,
    events::{Action, EventKind, Provided},
    provider, wire,
};
use serde_json::{Value, json};

const NOW: i64 = 1_730_900_000_000;

fn send(value: Value) -> Result<Event, &'static str> {
    provider::parse(value.to_string().as_bytes(), NOW)
}

fn base() -> Value {
    json!({"v": 1, "source": "aider", "session_id": "abc", "event": "RunStart"})
}

fn with(field: &str, value: Value) -> Value {
    let mut out = base();
    out[field] = value;
    out
}

fn provided(event: Event) -> Provided {
    let EventKind::Provided(p) = event.kind else {
        panic!("not provided");
    };
    p
}

#[test]
fn should_parse_a_minimal_run_start_when_v_source_session_id_and_event_are_present() {
    let p = provided(send(base()).unwrap());
    assert_eq!(p.session, "aider:abc");
    assert_eq!(p.source.as_str(), "aider");
    assert_eq!(p.action, Some(Action::RunStart));
    assert!(p.process.is_none() && p.claim.is_none());
}

#[test]
fn should_map_heartbeat_to_no_action_when_event_is_heartbeat() {
    let p = provided(send(with("event", json!("Heartbeat"))).unwrap());
    assert_eq!(p.action, None);
}

#[test]
fn should_reject_datagram_when_v_is_2_missing_a_string_or_a_float() {
    for v in [json!(2), json!("1"), json!(1.0), json!(null), json!(true), json!(-1)] {
        assert!(send(with("v", v.clone())).is_err(), "{v}");
    }
    let mut missing = base();
    missing.as_object_mut().unwrap().remove("v");
    assert!(send(missing).is_err());
}

#[test]
fn should_reject_datagram_when_larger_than_the_cap_even_if_valid_json() {
    let pad = "x".repeat(provider::PROVIDER_MAX);
    let big = with("label", json!(pad));
    assert!(send(big).is_err());
    let mut exact = base().to_string();
    exact.truncate(exact.len() - 1);
    exact.push_str(&format!(",\"pad\":\"{}\"}}", "x".repeat(provider::PROVIDER_MAX - exact.len() - 10)));
    assert_eq!(exact.len(), provider::PROVIDER_MAX);
    assert!(provider::parse(exact.as_bytes(), NOW).is_ok());
    exact.insert(1, ' ');
    assert!(provider::parse(exact.as_bytes(), NOW).is_err());
}

#[test]
fn should_reject_datagram_when_not_utf8_not_json_an_array_or_a_bare_string() {
    let junk: [&[u8]; 9] = [
        &[0xff, 0xfe, 0x00],
        b"",
        b"not json",
        b"[]",
        b"\"RunStart\"",
        b"null",
        b"42",
        b"{",
        b"{\"v\":1,}",
    ];
    for bytes in junk {
        assert!(provider::parse(bytes, NOW).is_err(), "{bytes:?}");
    }
    let mut invalid = base().to_string().into_bytes();
    invalid.insert(10, 0xc3);
    assert!(provider::parse(&invalid, NOW).is_err());
}

#[test]
fn should_reject_source_when_uppercase_empty_too_long_or_holding_forbidden_characters() {
    let long = "a".repeat(33);
    for source in [
        "Aider", "", long.as_str(), "a:b", "a/b", "a b", "a\0b", "claude", "codex", "pi", "é", "a.b",
    ] {
        assert!(send(with("source", json!(source))).is_err(), "{source:?}");
    }
    for source in [json!(1), json!(null), json!(["aider"])] {
        assert!(send(with("source", source)).is_err());
    }
    let longest = "a".repeat(32);
    assert!(send(with("source", json!(longest))).is_ok());
    assert!(send(with("source", json!("my-agent_2"))).is_ok());
    assert!(send(with("source", json!("claude2"))).is_ok());
}

#[test]
fn should_reject_session_id_when_empty_too_long_holding_control_characters_or_not_a_string() {
    let long = "a".repeat(201);
    for id in [json!(""), json!(long), json!("a\nb"), json!("a\u{0}b"), json!("a\u{7f}b"), json!(7), json!(null)] {
        assert!(send(with("session_id", id.clone())).is_err(), "{id}");
    }
    assert!(send(with("session_id", json!("a".repeat(200)))).is_ok());
    let mut missing = base();
    missing.as_object_mut().unwrap().remove("session_id");
    assert!(send(missing).is_err());
}

#[test]
fn should_reject_event_when_it_is_internal_unknown_or_miscased() {
    for event in [
        "PreToolUse", "ToolStart", "Usage", "ChildSpawn", "ProcessDetect", "ProcessDeath", "Rescan",
        "RunLimited", "Tick", "runstart", "RUNSTART", "", " RunStart",
    ] {
        assert!(send(with("event", json!(event))).is_err(), "{event:?}");
    }
    assert!(send(with("event", json!(3))).is_err());
    let mut missing = base();
    missing.as_object_mut().unwrap().remove("event");
    assert!(send(missing).is_err());
}

#[test]
fn should_accept_every_provider_event_name_when_spelled_exactly() {
    for event in [
        "SessionStart", "RunStart", "RunEnd", "RunFailed", "AttentionRaise", "AttentionClear",
        "SessionEnd", "Heartbeat",
    ] {
        assert!(send(with("event", json!(event))).is_ok(), "{event}");
    }
}

#[test]
fn should_ignore_unknown_fields_when_a_datagram_carries_extras() {
    let mut extra = base();
    extra["future"] = json!({"nested": [1, 2, 3]});
    extra["writer"] = json!("someone");
    extra["tool"] = json!("Bash");
    let p = provided(send(extra).unwrap());
    assert_eq!(p.session, "aider:abc");
}

#[test]
fn should_stamp_now_when_at_is_absent_negative_a_string_or_two_minutes_off() {
    assert_eq!(send(base()).unwrap().at, NOW);
    for at in [json!(-5), json!("1730900000000"), json!(NOW + 120_000), json!(NOW - 120_000), json!(1.5), json!(null), json!(i64::MIN)] {
        assert_eq!(send(with("at", at.clone())).unwrap().at, NOW, "{at}");
    }
}

#[test]
fn should_keep_at_when_it_is_within_the_skew() {
    assert_eq!(send(with("at", json!(NOW - 30_000))).unwrap().at, NOW - 30_000);
    assert_eq!(send(with("at", json!(NOW + 60_000))).unwrap().at, NOW + 60_000);
}

#[test]
fn should_drop_cwd_when_relative_or_over_1024_bytes() {
    for cwd in ["relative/path", "", "./x", &format!("/{}", "a".repeat(1024)), "/a\0b"] {
        let p = provided(send(with("cwd", json!(cwd))).unwrap());
        assert!(p.cwd.is_none(), "{cwd:?}");
    }
    let p = provided(send(with("cwd", json!("/abs/path"))).unwrap());
    assert_eq!(p.cwd.unwrap().to_str(), Some("/abs/path"));
    assert!(send(with("cwd", json!(5))).is_err());
}

#[test]
fn should_truncate_label_and_strip_control_characters_when_label_is_long_or_dirty() {
    let p = provided(send(with("label", json!("é".repeat(200)))).unwrap());
    assert_eq!(p.label.unwrap().chars().count(), 128);
    let p = provided(send(with("label", json!("a\nb\u{1b}[31mc"))).unwrap());
    assert_eq!(p.label.as_deref(), Some("ab[31mc"));
    for empty in [json!(""), json!("\n\t")] {
        assert!(provided(send(with("label", empty)).unwrap()).label.is_none());
    }
    assert!(send(with("label", json!(["x"]))).is_err());
}

#[test]
fn should_reject_datagram_when_pid_is_given_without_starttime_or_the_reverse() {
    let mut pid_only = base();
    pid_only["pid"] = json!(100);
    assert!(send(pid_only).is_err());
    let mut start_only = base();
    start_only["starttime"] = json!(100);
    assert!(send(start_only).is_err());
}

#[test]
fn should_carry_the_claim_when_pid_and_starttime_are_both_given() {
    let mut both = base();
    both["pid"] = json!(100);
    both["starttime"] = json!(555);
    assert_eq!(provided(send(both).unwrap()).claim, Some((100, 555)));
}

#[test]
fn should_reject_datagram_when_pid_or_starttime_has_the_wrong_type_or_range() {
    for (pid, starttime) in [
        (json!("100"), json!(5)),
        (json!(100), json!("5")),
        (json!(100), json!(-5)),
        (json!(1.5), json!(5)),
        (json!(i64::MAX), json!(5)),
        (json!(null), json!(5)),
    ] {
        let mut bad = base();
        bad["pid"] = pid.clone();
        bad["starttime"] = starttime.clone();
        assert!(send(bad).is_err(), "{pid} {starttime}");
    }
}

#[test]
fn should_refuse_to_encode_provided_when_journaling() {
    let event = send(base()).unwrap();
    assert!(wire::encode(&event).is_err());
}

#[test]
fn should_reject_a_wire_record_when_it_arrives_as_a_provider_datagram() {
    let record = wire::encode(&Event {
        at: 1,
        kind: EventKind::Tick,
    })
    .unwrap();
    assert!(provider::parse(&record, NOW).is_err());
}
