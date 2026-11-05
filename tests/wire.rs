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
