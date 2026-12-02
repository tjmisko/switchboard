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

fn reader_attach(session: Option<&str>) -> EventKind {
    EventKind::ReaderAttach {
        pid: 99,
        starttime: 123_456,
        window: 3,
        resource: "/home/u/.cache/limpid/b2a07c4c/answer.md".into(),
        title: "Answer".into(),
        agent: session.map(|_| "claude".into()),
        session: session.map(String::from),
    }
}

type Fields = (
    i32,
    u64,
    u32,
    String,
    String,
    Option<String>,
    Option<String>,
);

fn fields(kind: EventKind) -> Fields {
    let EventKind::ReaderAttach {
        pid,
        starttime,
        window,
        resource,
        title,
        agent,
        session,
    } = kind
    else {
        panic!("{kind:?}")
    };
    (pid, starttime, window, resource, title, agent, session)
}

#[test]
fn should_round_trip_a_reader_attach_when_it_names_a_window_page_and_session() {
    let kind = reader_attach(Some("b2a07c4c"));
    assert_eq!(fields(round_trip(kind.clone())), fields(kind));
}

#[test]
fn should_round_trip_a_reader_attach_when_it_has_no_session_title_or_page() {
    let kind = EventKind::ReaderAttach {
        pid: 99,
        starttime: 5,
        window: 0,
        resource: String::new(),
        title: String::new(),
        agent: None,
        session: None,
    };
    assert_eq!(fields(round_trip(kind.clone())), fields(kind));
}

#[test]
fn should_write_the_extended_tag_when_a_reader_attach_is_encoded() {
    let bytes = wire::encode(&Event {
        at: 1,
        kind: reader_attach(Some("s")),
    })
    .unwrap();
    assert_eq!(bytes[1], 24);
}

#[test]
fn should_decode_an_old_reader_attach_record_with_window_zero_and_no_page() {
    let mut bytes = vec![1, 22];
    bytes.extend(2_000i64.to_le_bytes());
    bytes.extend(99i32.to_le_bytes());
    bytes.extend(123_456u64.to_le_bytes());
    for (tag, text) in [(1u8, "claude"), (2, "b2a07c4c")] {
        bytes.push(tag);
        bytes.extend((text.len() as u16).to_le_bytes());
        bytes.extend(text.as_bytes());
    }
    let event = wire::decode(&bytes).unwrap();
    assert_eq!(event.at, 2_000);
    assert_eq!(
        fields(event.kind),
        (
            99,
            123_456,
            0,
            String::new(),
            String::new(),
            Some("claude".into()),
            Some("b2a07c4c".into())
        )
    );
}

#[test]
fn should_reject_a_reader_attach_when_the_window_bytes_are_cut_short() {
    let bytes = wire::encode(&Event {
        at: 1,
        kind: reader_attach(None),
    })
    .unwrap();
    assert!(wire::decode(&bytes[..bytes.len() - 2]).is_err());
    let header = 1 + 1 + 8 + 4 + 8;
    assert!(wire::decode(&bytes[..header + 2]).is_err());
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
    let mut bytes = vec![1, 25];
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
        reader_attach(None),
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
        reader_attach(Some("s")),
        EventKind::ReaderDetach { pid: 1 },
    ];
    for kind in events {
        assert!(!board.apply(Event { at: 10, kind }));
    }
}
