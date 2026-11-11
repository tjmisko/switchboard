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
            state: switchboard::sys::ProcState::Sleeping,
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
