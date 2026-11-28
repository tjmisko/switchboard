#![cfg(feature = "attention")]

use std::path::PathBuf;
use switchboard::model::events::{Event, EventKind, WindowContext};
use switchboard::{Switchboard, journal, wire};

fn round_trip(kind: EventKind) -> EventKind {
    let bytes = wire::encode(&Event { at: 2_000, kind }).unwrap();
    let event = wire::decode(&bytes).unwrap();
    assert_eq!(event.at, 2_000);
    assert_eq!(wire::encode(&event).unwrap(), bytes);
    event.kind
}

#[test]
fn should_round_trip_a_window_when_it_has_a_project() {
    let window = WindowContext {
        app: "foot".into(),
        pid: 4242,
        project: Some(PathBuf::from("/home/u/Projects/x")),
    };
    let EventKind::Window(back) = round_trip(EventKind::Window(window.clone())) else {
        panic!()
    };
    assert_eq!(back, window);
}

#[test]
fn should_round_trip_a_window_when_it_has_no_project() {
    let window = WindowContext {
        app: "org.mozilla.firefox".into(),
        pid: 7,
        project: None,
    };
    let EventKind::Window(back) = round_trip(EventKind::Window(window.clone())) else {
        panic!()
    };
    assert_eq!(back, window);
}

#[test]
fn should_reject_a_window_when_the_app_is_empty_or_too_long() {
    for app in [String::new(), "a".repeat(257)] {
        let kind = EventKind::Window(WindowContext {
            app,
            pid: 1,
            project: None,
        });
        let bytes = wire::encode(&Event { at: 1, kind }).unwrap();
        assert!(wire::decode(&bytes).is_err());
    }
}

#[test]
fn should_round_trip_input_when_active_and_when_idle() {
    for active in [true, false] {
        let EventKind::Input { active: back } = round_trip(EventKind::Input { active }) else {
            panic!()
        };
        assert_eq!(back, active);
    }
}

#[test]
fn should_reject_input_when_the_flag_is_not_zero_or_one() {
    let mut bytes = wire::encode(&Event {
        at: 1,
        kind: EventKind::Input { active: true },
    })
    .unwrap();
    *bytes.last_mut().unwrap() = 2;
    assert!(wire::decode(&bytes).is_err());
}

#[test]
fn should_round_trip_a_reader_attach_when_it_names_a_session() {
    let kind = EventKind::ReaderAttach {
        pid: 99,
        starttime: 123_456,
        agent: Some("claude".into()),
        session: Some("b2a07c4c".into()),
    };
    let EventKind::ReaderAttach {
        pid,
        starttime,
        agent,
        session,
    } = round_trip(kind)
    else {
        panic!()
    };
    assert_eq!((pid, starttime), (99, 123_456));
    assert_eq!(agent.as_deref(), Some("claude"));
    assert_eq!(session.as_deref(), Some("b2a07c4c"));
}

#[test]
fn should_round_trip_a_reader_attach_when_it_has_no_session() {
    let kind = EventKind::ReaderAttach {
        pid: 99,
        starttime: 5,
        agent: None,
        session: None,
    };
    let EventKind::ReaderAttach { agent, session, .. } = round_trip(kind) else {
        panic!()
    };
    assert_eq!((agent, session), (None, None));
}

#[test]
fn should_round_trip_a_reader_detach() {
    let EventKind::ReaderDetach { pid } = round_trip(EventKind::ReaderDetach { pid: 99 }) else {
        panic!()
    };
    assert_eq!(pid, 99);
}

#[test]
fn should_decode_an_old_activity_record_when_the_attention_tags_exist() {
    let mut bytes = vec![1, 7];
    bytes.extend(5i64.to_le_bytes());
    bytes.push(1);
    let event = wire::decode(&bytes).unwrap();
    assert_eq!(event.at, 5);
    assert!(matches!(event.kind, EventKind::Activity { active: true }));
}

#[test]
fn should_reject_an_unknown_tag_when_it_follows_the_attention_tags() {
    let mut bytes = vec![1, 24];
    bytes.extend(5i64.to_le_bytes());
    assert!(wire::decode(&bytes).is_err());
}

#[test]
fn should_not_journal_the_attention_events() {
    let events = [
        EventKind::Window(WindowContext {
            app: "foot".into(),
            pid: 1,
            project: None,
        }),
        EventKind::Input { active: true },
        EventKind::ReaderAttach {
            pid: 1,
            starttime: 2,
            agent: None,
            session: None,
        },
        EventKind::ReaderDetach { pid: 1 },
    ];
    for kind in events {
        assert!(!journal::kept(&kind));
    }
}

#[test]
fn should_leave_the_board_unchanged_when_attention_events_arrive() {
    let mut board = Switchboard::new();
    let events = [
        EventKind::Window(WindowContext {
            app: "foot".into(),
            pid: 1,
            project: None,
        }),
        EventKind::Input { active: false },
        EventKind::ReaderAttach {
            pid: 1,
            starttime: 2,
            agent: Some("claude".into()),
            session: Some("s".into()),
        },
        EventKind::ReaderDetach { pid: 1 },
    ];
    for kind in events {
        assert!(!board.apply(Event { at: 10, kind }));
    }
}
