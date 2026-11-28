use switchboard::{
    Harness,
    model::events::{Action, Event, EventKind, Hook},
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
            background: Default::default(),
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
            background: Default::default(),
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
            background: Default::default(),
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

fn background_hook(background: bool) -> Event {
    let mut event = hint_hook(false);
    if let EventKind::Hook(h) = &mut event.kind {
        h.background = if background { switchboard::model::events::Background::Firm } else { Default::default() };
    }
    event
}

#[test]
fn should_roundtrip_the_background_flag_when_it_is_set() {
    let bytes = wire::encode(&background_hook(true)).unwrap();
    let EventKind::Hook(h) = wire::decode(&bytes).unwrap().kind else {
        panic!("not a hook");
    };
    assert_eq!(h.background, switchboard::model::events::Background::Firm);
}

#[test]
fn should_leave_old_records_unchanged_when_background_is_not_set() {
    let plain = wire::encode(&background_hook(false)).unwrap();
    let flagged = wire::encode(&background_hook(true)).unwrap();
    assert_eq!(flagged.len(), plain.len() + 4);
    assert_eq!(&flagged[..plain.len()], &plain[..]);
    let EventKind::Hook(old) = wire::decode(&plain).unwrap().kind else {
        panic!("not a hook");
    };
    assert_eq!(old.background, Default::default());
}

#[test]
fn should_reject_the_record_when_the_background_tag_holds_another_value() {
    let mut bytes = wire::encode(&background_hook(true)).unwrap();
    *bytes.last_mut().unwrap() = 3;
    assert!(wire::decode(&bytes).is_err());
}

fn shell_hook() -> Event {
    let mut event = hint_hook(false);
    if let EventKind::Hook(h) = &mut event.kind {
        h.background = switchboard::model::events::Background::Shell;
    }
    event
}

#[test]
fn should_roundtrip_firm_and_shell_background_when_they_are_set() {
    for event in [background_hook(true), shell_hook()] {
        let EventKind::Hook(want) = &event.kind else {
            panic!("not a hook");
        };
        let EventKind::Hook(got) = wire::decode(&wire::encode(&event).unwrap()).unwrap().kind else {
            panic!("not a hook");
        };
        assert_eq!(got.background, want.background);
    }
}

#[test]
fn should_decode_an_old_background_record_as_firm_when_the_tag_holds_1() {
    let bytes = wire::encode(&background_hook(true)).unwrap();
    assert_eq!(&bytes[bytes.len() - 4..], &[8, 1, 0, 1]);
    let EventKind::Hook(h) = wire::decode(&bytes).unwrap().kind else {
        panic!("not a hook");
    };
    assert_eq!(h.background, switchboard::model::events::Background::Firm);
}

#[test]
fn should_encode_shell_background_as_tag_8_holding_2() {
    let bytes = wire::encode(&shell_hook()).unwrap();
    assert_eq!(&bytes[bytes.len() - 4..], &[8, 1, 0, 2]);
}

#[test]
fn should_reject_the_record_when_the_background_tag_holds_two_bytes() {
    let mut bytes = wire::encode(&background_hook(true)).unwrap();
    bytes.truncate(bytes.len() - 3);
    bytes.extend([2, 0, 1, 1]);
    assert!(wire::decode(&bytes).is_err());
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
            key: ProcessKey { pid: 42, starttime: 100, boot: 1 },
            suspended,
        },
    }
}

#[test]
fn should_roundtrip_a_process_suspend_record_when_suspended_is_true_and_when_false() {
    for suspended in [true, false] {
        let bytes = wire::encode(&suspend_event(suspended)).unwrap();
        let EventKind::ProcessSuspend { key, suspended: got } = wire::decode(&bytes).unwrap().kind else {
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
    bytes[at] = 4;
    assert!(wire::decode(&bytes).is_err());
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
fn should_roundtrip_shells_gone_when_encoding_it() {
    let key = ProcessKey { pid: 42, starttime: 7, boot: 1 };
    let bytes = wire::encode(&Event { at: 5, kind: EventKind::ShellsGone(key) }).unwrap();
    let EventKind::ShellsGone(got) = wire::decode(&bytes).unwrap().kind else {
        panic!("not shells gone");
    };
    assert_eq!(got, key);
}

fn tool_wait(writer: &str, end: Option<i64>) -> Event {
    Event {
        at: 5,
        kind: EventKind::ToolWaitObserved(switchboard::model::events::ToolWait {
            key: ProcessKey { pid: 42, starttime: 100, boot: 1 }.into(),
            session: "session".into(),
            writer: writer.into(),
            start: 1_000,
            end,
        }),
    }
}

#[test]
fn should_roundtrip_a_tool_wait_when_it_is_open_closed_or_on_the_root() {
    for event in [tool_wait("kid", None), tool_wait("kid", Some(31_000)), tool_wait("", Some(31_000))] {
        let decoded = wire::decode(&wire::encode(&event).unwrap()).unwrap();
        let (EventKind::ToolWaitObserved(want), EventKind::ToolWaitObserved(got)) = (&event.kind, &decoded.kind) else {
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
    for event in [tool_call("", "cargo test"), tool_call("kid", "é".repeat(300).as_str()), tool_call("", "")] {
        let decoded = wire::decode(&wire::encode(&event).unwrap()).unwrap();
        let (EventKind::ToolCallObserved(want), EventKind::ToolCallObserved(got)) = (&event.kind, &decoded.kind) else {
            panic!("wrong kind");
        };
        assert_eq!(got, want);
    }
}

#[test]
fn should_reject_a_tool_call_when_it_ends_before_it_starts_or_the_id_is_missing_or_it_is_truncated() {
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
    let EventKind::Hook(h) = &mut event.kind else { unreachable!() };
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
    let EventKind::Hook(h) = &mut event.kind else { unreachable!() };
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
            key: ProcessKey { pid: 1, starttime: 2, boot: 3 }.into(),
            session: "s".into(),
            message: "m".into(),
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
    assert_eq!(decode(&usage(Some("openrouter"))).provider.as_deref(), Some("openrouter"));
    assert_eq!(decode(&usage(None)).provider, None);
}
