use switchboard::{
    Harness,
    events::{Action, Event, EventKind, Hook},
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
            state: procfs::process::ProcState::Sleeping,
            starttime: 100,
            boot: 1,
        }),
        EventKind::ProcessDeath(key),
        EventKind::SessionStart {
            key,
            session: "test".into(),
        },
        EventKind::Hook(Hook {
            key: Some(key),
            session: "test".into(),
            writer: "ap0a-scan-freshness-6899fae2bd311b32".into(),
            correlation: Some("call".into()),
            action: Action::AttentionRaise,
            user_input: true,
            label: Some("test".into()),
            tool: None,
            hint: false,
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
