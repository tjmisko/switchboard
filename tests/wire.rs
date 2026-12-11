use switchboard::{
    Harness,
    model::events::{Action, ChildKind, ChildObservation, Event, EventKind, Hook},
    process::{Process, ProcessKey},
    wire,
};

#[test]
fn roundtrip_every_record_and_reject_bad_frames() {
    let key = ProcessKey {
        pid: 42,
        starttime: 100,
        boot: 1,
    };
    let kinds = vec![
        EventKind::ProcessDetect(Process {
            pid: 42,
            ppid: 1,
            tty: 34816,
            harness: Harness::Claude,
            cwd: Some("/tmp/α".into()),
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 100,
            boot: 1,
            parent: None,
        }),
        EventKind::ProcessDeath(key),
        EventKind::SessionStart {
            key: key.into(),
            session: "test".into(),
        },
        EventKind::Hook(Hook {
            key: Some(key.into()),
            session: "test".into(),
            writer: "ap0a-scan-freshness-6899fae2bd311b32".into(),
            correlation: Some("call".into()),
            action: Action::AttentionRaise,
            user_input: true,
            label: Some("test".into()),
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
        EventKind::Hook(Hook {
            key: None,
            session: "test".into(),
            writer: String::new(),
            correlation: Some("call".into()),
            action: Action::ToolStart,
            user_input: false,
            label: None,
            tool: Some("Bash".into()),
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
        EventKind::Tick,
    ];
    for kind in kinds {
        let event = Event { at: 12345, kind };
        let bytes = wire::encode(&event).unwrap();
        let decoded = wire::decode(&bytes).unwrap();
        assert_eq!(bytes, wire::encode(&decoded).unwrap());
        assert_eq!(format!("{event:?}"), format!("{decoded:?}"));
        for n in 0..10 {
            assert!(wire::decode(&bytes[..n]).is_err());
        }
        let mut bad = bytes.clone();
        bad[0] = 255;
        assert!(wire::decode(&bad).is_err());
        let mut bad = bytes;
        bad.push(255);
        assert!(wire::decode(&bad).is_err());
    }
    assert!(wire::decode(&vec![0; wire::MAX_RECORD + 1]).is_err());
}

fn hint_hook(hint: bool) -> Event {
    Event {
        at: 5,
        kind: EventKind::Hook(Hook {
            key: None,
            session: "s".into(),
            writer: String::new(),
            correlation: None,
            action: Action::RunEnd,
            user_input: false,
            label: None,
            tool: None,
            hint,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

#[test]
fn should_decode_hint_false_when_the_record_has_no_hint_tag() {
    let plain = wire::encode(&hint_hook(false)).unwrap();
    let hinted = wire::encode(&hint_hook(true)).unwrap();
    assert_eq!(hinted.len(), plain.len() + 4);
    let EventKind::Hook(old) = wire::decode(&plain).unwrap().kind else {
        panic!("not a hook");
    };
    assert!(!old.hint);
}

#[test]
fn should_roundtrip_the_hint_flag_when_it_is_set() {
    let bytes = wire::encode(&hint_hook(true)).unwrap();
    let EventKind::Hook(h) = wire::decode(&bytes).unwrap().kind else {
        panic!("not a hook");
    };
    assert!(h.hint);
}

fn old_background(tag: u8) -> Vec<u8> {
    let mut bytes = wire::encode(&hint_hook(false)).unwrap();
    bytes.extend([8, 1, 0, tag]);
    bytes
}

#[test]
fn should_decode_an_old_hook_when_it_carries_the_firm_background_tag() {
    let EventKind::Hook(h) = wire::decode(&old_background(1)).unwrap().kind else {
        panic!("not a hook");
    };
    assert_eq!(h.action, Action::RunEnd);
    assert!(!h.hint);
}

#[test]
fn should_decode_an_old_hook_when_it_carries_the_shell_background_tag() {
    let EventKind::Hook(h) = wire::decode(&old_background(2)).unwrap().kind else {
        panic!("not a hook");
    };
    assert_eq!(h.session, "s");
}

#[test]
fn should_not_write_a_background_tag_when_encoding_a_hook() {
    let plain = wire::encode(&hint_hook(false)).unwrap();
    assert_ne!(&plain[plain.len() - 4..], &[8, 1, 0, 1]);
    assert_eq!(plain.len() + 4, old_background(1).len());
}

#[test]
fn should_round_trip_every_process_state_when_encoding_a_detect() {
    use switchboard::sys::ProcState;
    for letter in "RSDZTtXKWPI".chars() {
        let state = ProcState::from_char(letter).unwrap();
        let event = Event {
            at: 1,
            kind: EventKind::ProcessDetect(Process {
                pid: 42,
                ppid: 1,
                tty: 7,
                harness: Harness::Codex,
                cwd: None,
                state,
                starttime: 100,
                boot: 1,
                parent: None,
            }),
        };
        let bytes = wire::encode(&event).unwrap();
        let EventKind::ProcessDetect(back) = wire::decode(&bytes).unwrap().kind else {
            panic!("not a detect");
        };
        assert_eq!(back.state, state);
        assert_eq!(bytes[bytes.len() - 1] as char, letter);
    }
}

fn suspend_event(suspended: bool) -> Event {
    Event {
        at: 7,
        kind: EventKind::ProcessSuspend {
            key: ProcessKey {
                pid: 42,
                starttime: 100,
                boot: 1,
            },
            suspended,
        },
    }
}

#[test]
fn should_roundtrip_a_process_suspend_record_when_suspended_is_true_and_when_false() {
    for suspended in [true, false] {
        let bytes = wire::encode(&suspend_event(suspended)).unwrap();
        let EventKind::ProcessSuspend {
            key,
            suspended: got,
        } = wire::decode(&bytes).unwrap().kind
        else {
            panic!("not a suspend");
        };
        assert_eq!((key.pid, got), (42, suspended));
    }
}

#[test]
fn should_reject_a_process_suspend_record_when_the_flag_byte_is_not_0_or_1() {
    let mut bytes = wire::encode(&suspend_event(true)).unwrap();
    *bytes.last_mut().unwrap() = 2;
    assert!(wire::decode(&bytes).is_err());
}

#[test]
fn should_reject_a_process_suspend_record_when_it_is_truncated_before_the_flag() {
    let bytes = wire::encode(&suspend_event(true)).unwrap();
    assert!(wire::decode(&bytes[..bytes.len() - 1]).is_err());
}

fn external_detect(source: &str) -> Event {
    Event {
        at: 9,
        kind: EventKind::ProcessDetect(Process {
            pid: 42,
            ppid: 0,
            tty: 0,
            harness: Harness::from_name(source).unwrap(),
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 100,
            boot: 1,
            parent: None,
        }),
    }
}

#[test]
fn should_roundtrip_process_detect_when_harness_is_external() {
    let event = external_detect("aider");
    let bytes = wire::encode(&event).unwrap();
    let decoded = wire::decode(&bytes).unwrap();
    assert_eq!(format!("{event:?}"), format!("{decoded:?}"));
    let EventKind::ProcessDetect(p) = decoded.kind else {
        panic!("not a detect");
    };
    assert_eq!(p.harness.name(), "aider");
}

#[test]
fn should_reject_process_detect_when_external_source_tag_is_missing() {
    let mut bytes = wire::encode(&external_detect("aider")).unwrap();
    bytes.truncate(bytes.len() - 3 - "aider".len());
    assert!(wire::decode(&bytes).is_err());
}

#[test]
fn should_reject_process_detect_when_external_source_is_invalid() {
    let good = wire::encode(&external_detect("aider")).unwrap();
    for bad in [&b"AIDER"[..], b"claude", b"ai der", b"", &[0xff; 5]] {
        let mut bytes = good[..good.len() - 5].to_vec();
        bytes.extend((bad.len() as u16).to_le_bytes());
        bytes.extend(bad);
        let at = good.len() - 5 - 3;
        assert_eq!(bytes[at], 2);
        assert!(wire::decode(&bytes).is_err(), "{bad:?}");
    }
}

#[test]
fn should_reject_process_detect_when_harness_byte_is_unknown() {
    let mut bytes = wire::encode(&external_detect("aider")).unwrap();
    let at = 1 + 1 + 8 + 4 + 8 + 16 + 4 + 4;
    assert_eq!(bytes[at], 3);
    bytes[at] = 5;
    assert!(wire::decode(&bytes).is_err());
}

#[test]
fn should_roundtrip_process_detect_when_harness_is_opencode() {
    let mut event = external_detect("aider");
    let EventKind::ProcessDetect(p) = &mut event.kind else {
        panic!("not a detect");
    };
    p.harness = Harness::Opencode;
    let bytes = wire::encode(&event).unwrap();
    assert_eq!(bytes[1 + 1 + 8 + 4 + 8 + 16 + 4 + 4], 4);
    let EventKind::ProcessDetect(p) = wire::decode(&bytes).unwrap().kind else {
        panic!("not a detect");
    };
    assert_eq!(p.harness, Harness::Opencode);
}

#[test]
fn should_decode_old_rows_when_harness_is_a_builtin_without_a_source_tag() {
    let event = Event {
        at: 9,
        kind: EventKind::ProcessDetect(Process {
            pid: 42,
            ppid: 0,
            tty: 5,
            harness: Harness::Pi,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 100,
            boot: 1,
            parent: None,
        }),
    };
    let bytes = wire::encode(&event).unwrap();
    let EventKind::ProcessDetect(p) = wire::decode(&bytes).unwrap().kind else {
        panic!("not a detect");
    };
    assert_eq!(p.harness, Harness::Pi);
}

#[test]
fn should_replay_an_old_shells_gone_record_as_a_tick_when_decoding_kind_13() {
    let key = ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 1,
    };
    let mut bytes = wire::encode(&Event {
        at: 5,
        kind: EventKind::ProcessDeath(key),
    })
    .unwrap();
    bytes[1] = 13;
    let event = wire::decode(&bytes).unwrap();
    assert_eq!(event.at, 5);
    assert!(matches!(event.kind, EventKind::Tick));
}

fn tool_wait(writer: &str, end: Option<i64>) -> Event {
    Event {
        at: 5,
        kind: EventKind::ToolWaitObserved(switchboard::model::events::ToolWait {
            key: ProcessKey {
                pid: 42,
                starttime: 100,
                boot: 1,
            }
            .into(),
            session: "session".into(),
            writer: writer.into(),
            start: 1_000,
            end,
        }),
    }
}

#[test]
fn should_roundtrip_a_tool_wait_when_it_is_open_closed_or_on_the_root() {
    for event in [
        tool_wait("kid", None),
        tool_wait("kid", Some(31_000)),
        tool_wait("", Some(31_000)),
    ] {
        let decoded = wire::decode(&wire::encode(&event).unwrap()).unwrap();
        let (EventKind::ToolWaitObserved(want), EventKind::ToolWaitObserved(got)) =
            (&event.kind, &decoded.kind)
        else {
            panic!("wrong kind");
        };
        assert_eq!(got, want);
    }
}

#[test]
fn should_reject_a_tool_wait_when_it_ends_before_it_starts() {
    let bytes = wire::encode(&tool_wait("kid", Some(999))).unwrap();
    assert!(wire::decode(&bytes).is_err());
}

fn tool_call(writer: &str, command: &str) -> Event {
    Event {
        at: 5,
        kind: EventKind::ToolCallObserved(switchboard::model::events::ToolCall {
            session: "session".into(),
            writer: writer.into(),
            id: "toolu_a".into(),
            start: 1_000,
            end: 31_000,
            command: command.into(),
            description: "Run tests".into(),
            category: "cargo test".into(),
        }),
    }
}

#[test]
fn should_roundtrip_a_tool_call_when_it_is_on_the_root_or_a_subagent_or_has_no_text() {
    for event in [
        tool_call("", "cargo test"),
        tool_call("kid", "é".repeat(300).as_str()),
        tool_call("", ""),
    ] {
        let decoded = wire::decode(&wire::encode(&event).unwrap()).unwrap();
        let (EventKind::ToolCallObserved(want), EventKind::ToolCallObserved(got)) =
            (&event.kind, &decoded.kind)
        else {
            panic!("wrong kind");
        };
        assert_eq!(got, want);
    }
}

#[test]
fn should_reject_a_tool_call_when_it_ends_before_it_starts_or_the_id_is_missing_or_it_is_truncated()
{
    let mut early = tool_call("", "ls");
    if let EventKind::ToolCallObserved(call) = &mut early.kind {
        call.end = 999;
    }
    assert!(wire::decode(&wire::encode(&early).unwrap()).is_err());
    let mut nameless = tool_call("", "ls");
    if let EventKind::ToolCallObserved(call) = &mut nameless.kind {
        call.id.clear();
    }
    assert!(wire::decode(&wire::encode(&nameless).unwrap()).is_err());
    let bytes = wire::encode(&tool_call("", "ls")).unwrap();
    for n in 0..20 {
        assert!(wire::decode(&bytes[..n]).is_err());
    }
}

#[test]
fn should_decode_an_old_hook_record_with_no_model_as_none() {
    let old: Vec<u8> = vec![
        1, 3, 5, 0, 0, 0, 0, 0, 0, 0, // version, kind, at
        0, 3, 0, // no key, RunEnd, no user input
        2, 1, 0, b's', // session
        3, 0, 0, // writer
    ];
    let EventKind::Hook(h) = wire::decode(&old).unwrap().kind else {
        panic!("not a hook");
    };
    assert_eq!((h.model, h.provider, h.agent_type), (None, None, None));
    assert_eq!(h.session, "s");
}

#[test]
fn should_round_trip_model_provider_and_agent_type_through_the_wire() {
    let mut event = hint_hook(false);
    let EventKind::Hook(h) = &mut event.kind else {
        unreachable!()
    };
    h.model = Some("claude-opus-5-5".into());
    h.provider = Some("bedrock".into());
    h.agent_type = Some("Explore".into());
    let bytes = wire::encode(&event).unwrap();
    let EventKind::Hook(h) = wire::decode(&bytes).unwrap().kind else {
        panic!("not a hook");
    };
    assert_eq!(h.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(h.provider.as_deref(), Some("bedrock"));
    assert_eq!(h.agent_type.as_deref(), Some("Explore"));
}

#[test]
fn should_reject_a_hook_record_when_an_identity_field_is_over_the_cap() {
    let mut event = hint_hook(false);
    let EventKind::Hook(h) = &mut event.kind else {
        unreachable!()
    };
    h.model = Some("m".repeat(257));
    let bytes = wire::encode(&event).unwrap();
    assert!(wire::decode(&bytes).is_err());
}

#[test]
fn should_round_trip_the_provider_on_a_usage_record_and_decode_old_ones_as_none() {
    let usage = |provider: Option<&str>| Event {
        at: 5,
        kind: EventKind::Usage(switchboard::model::events::Usage {
            at: 5,
            key: ProcessKey {
                pid: 1,
                starttime: 2,
                boot: 3,
            }
            .into(),
            session: "s".into(),
            message: "m".into(),
            child: None,
            model: "x".into(),
            provider: provider.map(str::to_owned),
            tokens: [1, 2, 3, 4],
            cost_micros: None,
        }),
    };
    let decode = |event: &Event| {
        let EventKind::Usage(u) = wire::decode(&wire::encode(event).unwrap()).unwrap().kind else {
            panic!("not usage");
        };
        u
    };
    assert_eq!(
        decode(&usage(Some("openrouter"))).provider.as_deref(),
        Some("openrouter")
    );
    assert_eq!(decode(&usage(None)).provider, None);
}

#[test]
fn should_round_trip_the_child_on_a_usage_record_when_one_is_named() {
    let event = Event {
        at: 5,
        kind: EventKind::Usage(switchboard::model::events::Usage {
            at: 5,
            key: ProcessKey {
                pid: 1,
                starttime: 2,
                boot: 3,
            }
            .into(),
            session: "s".into(),
            message: "a1:m".into(),
            child: Some("a1".into()),
            model: "x".into(),
            provider: None,
            tokens: [1, 2, 3, 4],
            cost_micros: None,
        }),
    };
    let EventKind::Usage(u) = wire::decode(&wire::encode(&event).unwrap()).unwrap().kind else {
        panic!("not usage");
    };
    assert_eq!(u.child.as_deref(), Some("a1"));
}

fn child_seen(kind: ChildKind) -> Event {
    Event {
        at: 500,
        kind: EventKind::ChildObserved(ChildObservation {
            key: ProcessKey {
                pid: 42,
                starttime: 100,
                boot: 1,
            }
            .into(),
            session: "s".into(),
            id: "run".into(),
            label: "build".into(),
            start: 100,
            last_activity: 200,
            end: Some(300),
            blocking: false,
            in_flight: false,
            kind,
        }),
    }
}

fn decoded_child(bytes: &[u8]) -> ChildObservation {
    let EventKind::ChildObserved(c) = wire::decode(bytes).unwrap().kind else {
        panic!("not a child observation");
    };
    c
}

#[test]
fn should_round_trip_the_child_kind_when_it_is_workflow_or_plain() {
    for kind in [ChildKind::Workflow, ChildKind::Plain] {
        let event = child_seen(kind);
        let bytes = wire::encode(&event).unwrap();
        assert_eq!(decoded_child(&bytes).kind, kind);
        assert_eq!(bytes, wire::encode(&wire::decode(&bytes).unwrap()).unwrap());
    }
}

#[test]
fn should_decode_an_old_child_record_as_plain_when_it_has_no_kind_tag() {
    let plain = wire::encode(&child_seen(ChildKind::Plain)).unwrap();
    let workflow = wire::encode(&child_seen(ChildKind::Workflow)).unwrap();
    assert_eq!(workflow[..plain.len()], plain[..]);
    assert_eq!(workflow[plain.len()..], [8, 0, 0]);
    assert_eq!(decoded_child(&plain).kind, ChildKind::Plain);
}

#[test]
fn should_keep_the_worker_kind_plain_when_a_worker_record_round_trips() {
    let EventKind::ChildObserved(child) = child_seen(ChildKind::Plain).kind else {
        unreachable!()
    };
    let event = Event {
        at: 500,
        kind: EventKind::WorkerObserved {
            child,
            worker: switchboard::model::workflows::Worker {
                session: "s".into(),
                id: "run".into(),
                workflow: "flow".into(),
                description: String::new(),
                phase: String::new(),
            },
        },
    };
    let EventKind::WorkerObserved { child, worker } =
        wire::decode(&wire::encode(&event).unwrap()).unwrap().kind
    else {
        panic!("not a worker");
    };
    assert_eq!(child.kind, ChildKind::Plain);
    assert_eq!(worker.workflow, "flow");
}

#[test]
fn should_accept_a_workflow_run_when_its_id_has_no_provider_prefix() {
    let run = switchboard::model::workflows::Run {
        session: "s".into(),
        id: "run-1".into(),
        label: "build".into(),
        start: 100,
        last_activity: 200,
        end: None,
        status: "running".into(),
        updated_at: 200,
    };
    let event = Event {
        at: 500,
        kind: EventKind::WorkflowObserved {
            key: ProcessKey {
                pid: 42,
                starttime: 100,
                boot: 1,
            }
            .into(),
            run: run.clone(),
        },
    };
    let EventKind::WorkflowObserved { run: decoded, .. } =
        wire::decode(&wire::encode(&event).unwrap()).unwrap().kind
    else {
        panic!("not a workflow");
    };
    assert_eq!(decoded, run);
}
