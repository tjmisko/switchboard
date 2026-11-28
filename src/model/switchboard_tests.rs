use super::*;
use crate::model::events::{BlockSighting, Hook};
use crate::process::ProcessKey;
use crate::{Harness, Process};

fn key() -> ProcessKey {
    ProcessKey { pid: 42, starttime: 7, boot: 1 }
}

fn at(at: i64, kind: EventKind) -> Event {
    Event { at, kind }
}

fn hook(session: &str, action: Action, time: i64) -> Event {
    at(
        time,
        EventKind::Hook(Hook {
            key: Some(key().into()),
            session: session.into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            background: Default::default(),
            model: None,
            provider: None,
            agent_type: None,
        }),
    )
}

fn watched() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(at(
        1,
        EventKind::ProcessDetect(Process {
            pid: 42,
            ppid: 1,
            tty: 42,
            harness: Harness::Codex,
            cwd: None,
            state: crate::sys::ProcState::Sleeping,
            starttime: 7,
            boot: 1,
        }),
    ));
    board.apply(hook("s", Action::RunStart, 10));
    board.apply(at(
        30,
        EventKind::BlockSighting(BlockSighting {
            key: key().into(),
            session: "s".into(),
            pane: "pane".into(),
            blocked: Some(true),
        }),
    ));
    assert!(board.sightings.contains_key(&AgentKey::Process(key())));
    board
}

#[test]
fn should_forget_a_sighting_when_the_session_ends() {
    let mut board = watched();
    board.apply(hook("s", Action::SessionEnd, 35));
    assert!(board.sightings.is_empty());
}

#[test]
fn should_forget_a_sighting_when_the_process_suspends() {
    let mut board = watched();
    board.apply(at(35, EventKind::ProcessSuspend { key: key(), suspended: true }));
    assert!(board.sightings.is_empty());
}

#[test]
fn should_forget_a_sighting_when_the_agent_rebinds_to_another_session() {
    let mut board = watched();
    board.apply(at(
        35,
        EventKind::SessionStart { key: key().into(), session: "other".into() },
    ));
    assert!(board.sightings.is_empty());
}

#[test]
fn should_forget_a_sighting_when_its_process_dies() {
    let mut board = watched();
    board.apply(at(35, EventKind::ProcessDeath(key())));
    assert!(board.sightings.is_empty());
}
