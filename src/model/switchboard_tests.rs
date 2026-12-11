use super::*;
use crate::model::events::{BlockSighting, Hook};
use crate::process::ProcessKey;
use crate::settled::BindingChange;
use crate::{Harness, Process};

fn key() -> ProcessKey {
    ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 1,
    }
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
            parent: None,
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
    board.apply(at(
        35,
        EventKind::ProcessSuspend {
            key: key(),
            suspended: true,
        },
    ));
    assert!(board.sightings.is_empty());
}

#[test]
fn should_forget_a_sighting_when_the_agent_rebinds_to_another_session() {
    let mut board = watched();
    board.apply(at(
        35,
        EventKind::SessionStart {
            key: key().into(),
            session: "other".into(),
        },
    ));
    assert!(board.sightings.is_empty());
}

#[test]
fn should_forget_a_sighting_when_its_process_dies() {
    let mut board = watched();
    board.apply(at(35, EventKind::ProcessDeath(key())));
    assert!(board.sightings.is_empty());
}

fn process_key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 7,
        boot: 1,
    }
}

fn claude(pid: i32) -> Event {
    at(
        1,
        EventKind::ProcessDetect(Process {
            pid,
            ppid: 1,
            tty: pid,
            harness: Harness::Claude,
            cwd: None,
            state: crate::sys::ProcState::Sleeping,
            starttime: 7,
            boot: 1,
            parent: None,
        }),
    )
}

fn hook_for(pid: i32, session: &str, action: Action, time: i64) -> Event {
    let Event {
        kind: EventKind::Hook(hook),
        ..
    } = hook(session, action, time)
    else {
        unreachable!()
    };
    at(
        time,
        EventKind::Hook(Hook {
            key: Some(process_key(pid).into()),
            ..hook
        }),
    )
}

fn open(session: &str, pid: i32, start: i64, source: &'static str) -> BindingChange {
    BindingChange::Open {
        session: session.into(),
        key: process_key(pid).into(),
        start,
        source,
    }
}

fn close(session: &str, pid: i32, end: i64) -> BindingChange {
    BindingChange::Close {
        session: session.into(),
        key: process_key(pid).into(),
        end,
    }
}

#[test]
fn should_open_a_hook_binding_when_a_hook_names_a_session() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(hook_for(42, "s", Action::SessionStart, 10));
    assert_eq!(
        board.take_settled().bindings,
        vec![open("s", 42, 10, "hook")]
    );
}

#[test]
fn should_label_a_snapshot_binding_by_its_evidence_when_any_harness_sends_one() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(at(
        10,
        EventKind::SessionSnapshot(crate::model::events::Snapshot {
            key: process_key(42).into(),
            session: "s".into(),
            previous: None,
            since: 10,
            status: crate::model::status::Status::Idle,
            user_input: false,
        }),
    ));
    let sources: Vec<_> = board
        .take_settled()
        .bindings
        .into_iter()
        .filter_map(|change| match change {
            BindingChange::Open { source, .. } => Some(source),
            _ => None,
        })
        .collect();
    assert_eq!(sources, vec!["snapshot"]);
}

#[test]
fn should_open_a_session_file_binding_when_a_session_link_arrives() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(at(
        10,
        EventKind::SessionStart {
            key: process_key(42).into(),
            session: "s".into(),
        },
    ));
    assert_eq!(
        board.take_settled().bindings,
        vec![open("s", 42, 10, "session_file")]
    );
}

#[test]
fn should_close_one_binding_and_open_the_next_on_the_same_process_when_the_session_is_cleared() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(hook_for(42, "s1", Action::SessionStart, 10));
    board.apply(hook_for(42, "s2", Action::SessionStart, 20));
    assert_eq!(
        board.take_settled().bindings,
        vec![
            open("s1", 42, 10, "hook"),
            close("s1", 42, 20),
            open("s2", 42, 20, "hook")
        ]
    );
}

#[test]
fn should_close_the_binding_when_the_process_ends() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(hook_for(42, "s", Action::SessionStart, 10));
    board.apply(at(30, EventKind::ProcessDeath(process_key(42))));
    assert_eq!(
        board.take_settled().bindings,
        vec![open("s", 42, 10, "hook"), close("s", 42, 30)]
    );
}

#[test]
fn should_open_a_binding_on_a_new_process_when_an_existing_session_is_resumed() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(hook_for(42, "s", Action::SessionStart, 10));
    board.apply(at(30, EventKind::ProcessDeath(process_key(42))));
    board.apply(claude(43));
    board.apply(hook_for(43, "s", Action::SessionStart, 50));
    assert_eq!(
        board.take_settled().bindings,
        vec![
            open("s", 42, 10, "hook"),
            close("s", 42, 30),
            open("s", 43, 50, "hook")
        ]
    );
}

#[test]
fn should_close_the_victims_binding_when_a_second_process_takes_the_session() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(claude(43));
    board.apply(hook_for(42, "s", Action::SessionStart, 10));
    board.apply(hook_for(43, "s", Action::SessionStart, 50));
    assert_eq!(
        board.take_settled().bindings,
        vec![
            open("s", 42, 10, "hook"),
            close("s", 42, 50),
            open("s", 43, 50, "hook")
        ]
    );
}

#[test]
fn should_record_the_parent_session_when_a_nested_process_binds() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(claude(43));
    let nested = board.index[&AgentKey::Process(process_key(43))];
    board.agents[nested].parent = Some(process_key(42));
    board.apply(hook_for(42, "outer", Action::SessionStart, 10));
    board.apply(hook_for(43, "inner", Action::SessionStart, 20));
    let settled = board.take_settled();
    let row = settled
        .sessions
        .iter()
        .find(|row| row.session == "inner")
        .unwrap();
    assert_eq!(row.parent_session.as_deref(), Some("outer"));
    assert_eq!(row.parent_kind.as_deref(), Some("nested"));
    let outer = settled
        .sessions
        .iter()
        .find(|row| row.session == "outer")
        .unwrap();
    assert_eq!(
        (outer.parent_session.clone(), outer.parent_kind.clone()),
        (None, None)
    );
}

#[test]
fn should_leave_the_parent_session_empty_when_the_parent_holds_no_session() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(claude(43));
    let nested = board.index[&AgentKey::Process(process_key(43))];
    board.agents[nested].parent = Some(process_key(42));
    board.apply(hook_for(43, "inner", Action::SessionStart, 20));
    let settled = board.take_settled();
    let row = settled
        .sessions
        .iter()
        .find(|row| row.session == "inner")
        .unwrap();
    assert_eq!(row.parent_session, None);
}

#[test]
fn should_not_open_a_binding_when_a_reported_agent_names_a_session() {
    let mut board = Switchboard::new();
    board.apply(at(
        1,
        EventKind::ReportedDetect {
            source: crate::harness::Source::parse("sidecar").unwrap(),
            serial: 1,
            cwd: None,
        },
    ));
    board.apply(at(
        10,
        EventKind::SessionStart {
            key: AgentKey::Reported { serial: 1 },
            session: "r".into(),
        },
    ));
    let settled = board.take_settled();
    assert!(settled.bindings.is_empty());
    assert_eq!(settled.sessions.len(), 1);
}

#[test]
fn should_carry_the_model_and_provider_into_the_session_row_when_usage_names_them() {
    let mut board = Switchboard::new();
    board.apply(claude(42));
    board.apply(hook_for(42, "s", Action::SessionStart, 10));
    drop(board.take_settled());
    board.apply(at(
        20,
        EventKind::Usage(crate::model::events::Usage {
            session: "s".into(),
            message: "m".into(),
            child: None,
            at: 20,
            key: process_key(42).into(),
            model: "opus".into(),
            provider: Some("anthropic".into()),
            tokens: [1, 1, 0, 0],
            cost_micros: None,
        }),
    ));
    let settled = board.take_settled();
    let row = settled
        .sessions
        .iter()
        .find(|row| row.session == "s")
        .unwrap();
    assert_eq!(
        (row.model.as_deref(), row.provider.as_deref()),
        (Some("opus"), Some("anthropic"))
    );
}
