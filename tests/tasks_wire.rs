mod common;

use switchboard::model::agents::AgentKey;
use switchboard::model::events::{
    Action, Descendant, Event, EventKind, Hook, TaskDeclared, ToolWait, TreeDiff,
};
use switchboard::model::tasks::{EndReason, ProcessOrigin, Role, TaskId, TaskKind};
use switchboard::{Harness, Process, Switchboard, journal, process::ProcessKey, wire};

const AGENT: i32 = 42;

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 7,
        boot: 9,
    }
}

fn agent() -> AgentKey {
    key(AGENT).into()
}

fn declared(id: TaskId, kind: TaskKind, command: Option<&str>, role: Option<Role>) -> TaskDeclared {
    TaskDeclared {
        key: Some(agent()),
        session: "s".into(),
        id,
        kind,
        command: command.map(str::to_owned),
        role,
        start: 1_000,
    }
}

fn descendant(
    pid: i32,
    origin: ProcessOrigin,
    command: Option<&str>,
    listening: bool,
) -> Descendant {
    Descendant {
        key: key(pid),
        ppid: AGENT,
        start: 1_500,
        command: command.map(str::to_owned),
        origin,
        listening,
    }
}

fn tree(started: Vec<Descendant>) -> TreeDiff {
    TreeDiff {
        harness: key(AGENT),
        full: true,
        more: false,
        started,
        ended: vec![key(60), key(61)],
        listening: vec![key(50)],
    }
}

fn round_trip(kind: EventKind) -> EventKind {
    let bytes = wire::encode(&Event { at: 2_000, kind }).unwrap();
    let event = wire::decode(&bytes).unwrap();
    assert_eq!(event.at, 2_000);
    assert_eq!(wire::encode(&event).unwrap(), bytes);
    event.kind
}

#[test]
fn should_round_trip_each_of_kinds_16_to_19_through_wire_encode_and_decode() {
    for task in [
        declared(
            TaskId::Harness("bg1".into()),
            TaskKind::Process,
            Some("npm run dev ✓"),
            Some(Role::Service),
        ),
        declared(
            TaskId::Process(key(50)),
            TaskKind::Timer,
            None,
            Some(Role::Work),
        ),
        TaskDeclared {
            key: None,
            ..declared(TaskId::Harness("a".into()), TaskKind::Agent, None, None)
        },
        declared(
            TaskId::Harness("x".into()),
            TaskKind::External,
            Some(""),
            None,
        ),
    ] {
        let EventKind::TaskStarted(back) = round_trip(EventKind::TaskStarted(task.clone())) else {
            panic!()
        };
        assert_eq!(back, task);
    }
    for reason in [
        EndReason::Exited,
        EndReason::Withdrawn,
        EndReason::Expired,
        EndReason::OwnerGone,
    ] {
        let ended = EventKind::TaskEnded {
            key: None,
            session: "s".into(),
            id: TaskId::Process(key(50)),
            reason,
        };
        let EventKind::TaskEnded {
            key: owner,
            session,
            id,
            reason: back,
        } = round_trip(ended)
        else {
            panic!()
        };
        assert_eq!(
            (owner, session.as_str(), id, back),
            (None, "s", TaskId::Process(key(50)), reason)
        );
    }
    let tasks = vec![
        declared(
            TaskId::Harness("a".into()),
            TaskKind::Process,
            Some("cargo test"),
            None,
        ),
        declared(
            TaskId::Harness("b".into()),
            TaskKind::Agent,
            None,
            Some(Role::Work),
        ),
    ];
    let snapshot = EventKind::TaskSnapshot {
        key: Some(agent()),
        session: "s".into(),
        tasks: tasks.clone(),
    };
    let EventKind::TaskSnapshot {
        key,
        session,
        tasks: back,
    } = round_trip(snapshot)
    else {
        panic!()
    };
    assert_eq!((key, session.as_str(), back), (Some(agent()), "s", tasks));
    let empty = EventKind::TaskSnapshot {
        key: None,
        session: "s".into(),
        tasks: vec![],
    };
    let EventKind::TaskSnapshot { tasks: back, .. } = round_trip(empty) else {
        panic!()
    };
    assert!(back.is_empty());
    let diff = tree(vec![
        descendant(50, ProcessOrigin::Runner, Some("bash -c x"), true),
        descendant(51, ProcessOrigin::Tool, None, false),
        descendant(52, ProcessOrigin::Direct, Some(""), false),
        descendant(53, ProcessOrigin::Unknown, Some("ünï"), false),
    ]);
    let EventKind::ProcessTreeObserved(back) =
        round_trip(EventKind::ProcessTreeObserved(diff.clone()))
    else {
        panic!()
    };
    assert_eq!(back, diff);
    let bare = TreeDiff {
        full: false,
        more: false,
        started: vec![],
        ended: vec![],
        listening: vec![],
        ..diff
    };
    let EventKind::ProcessTreeObserved(back) =
        round_trip(EventKind::ProcessTreeObserved(bare.clone()))
    else {
        panic!()
    };
    assert_eq!(back, bare);
    let chunked = TreeDiff { more: true, ..bare };
    let EventKind::ProcessTreeObserved(back) =
        round_trip(EventKind::ProcessTreeObserved(chunked.clone()))
    else {
        panic!()
    };
    assert_eq!(back, chunked);
}

#[test]
fn should_still_decode_kinds_13_and_14_when_replaying_old_records() {
    let mut gone = wire::encode(&Event {
        at: 5,
        kind: EventKind::ProcessDeath(key(AGENT)),
    })
    .unwrap();
    gone[1] = 13;
    assert!(matches!(wire::decode(&gone).unwrap().kind, EventKind::Tick));
    let wait = ToolWait {
        key: agent(),
        session: "s".into(),
        writer: String::new(),
        start: 1,
        end: Some(4),
    };
    let bytes = wire::encode(&Event {
        at: 5,
        kind: EventKind::ToolWaitObserved(wait.clone()),
    })
    .unwrap();
    assert_eq!(bytes[1], 14);
    assert!(
        matches!(wire::decode(&bytes).unwrap().kind, EventKind::ToolWaitObserved(w) if w == wait)
    );
}

#[test]
fn should_reject_a_tree_diff_when_it_has_more_than_tree_chunk_started_entries() {
    let started: Vec<Descendant> = (0..wire::TREE_CHUNK as i32 + 1)
        .map(|n| descendant(100 + n, ProcessOrigin::Tool, Some("x"), false))
        .collect();
    let over = TreeDiff {
        started: started.clone(),
        ..tree(vec![])
    };
    assert!(
        wire::encode(&Event {
            at: 1,
            kind: EventKind::ProcessTreeObserved(over)
        })
        .is_err()
    );
    let at_cap = TreeDiff {
        started: started[..wire::TREE_CHUNK].to_vec(),
        ..tree(vec![])
    };
    let bytes = wire::encode(&Event {
        at: 1,
        kind: EventKind::ProcessTreeObserved(at_cap),
    })
    .unwrap();
    assert!(bytes.len() <= wire::MAX_RECORD);
    let ended = TreeDiff {
        ended: (0..wire::TREE_CHUNK as i32 + 1).map(key).collect(),
        ..tree(vec![])
    };
    assert!(
        wire::encode(&Event {
            at: 1,
            kind: EventKind::ProcessTreeObserved(ended)
        })
        .is_err()
    );
}

#[test]
fn should_reject_a_snapshot_when_it_lists_more_than_the_cap() {
    let tasks: Vec<TaskDeclared> = (0..=wire::SNAPSHOT_CAP)
        .map(|n| {
            declared(
                TaskId::Harness(format!("t{n}")),
                TaskKind::Process,
                Some("x"),
                None,
            )
        })
        .collect();
    let over = EventKind::TaskSnapshot {
        key: None,
        session: "s".into(),
        tasks: tasks.clone(),
    };
    assert!(wire::encode(&Event { at: 1, kind: over }).is_err());
    let full = EventKind::TaskSnapshot {
        key: None,
        session: "s".into(),
        tasks: tasks[..wire::SNAPSHOT_CAP].to_vec(),
    };
    assert!(wire::encode(&Event { at: 1, kind: full }).is_ok());
}

#[test]
fn should_reject_a_task_record_when_it_is_truncated_or_malformed() {
    let started = EventKind::TaskStarted(declared(
        TaskId::Harness("bg".into()),
        TaskKind::Process,
        Some("x"),
        None,
    ));
    let bytes = wire::encode(&Event {
        at: 1,
        kind: started,
    })
    .unwrap();
    for cut in 0..bytes.len() {
        assert!(wire::decode(&bytes[..cut]).is_err(), "cut {cut}");
    }
    let mut bad_kind = bytes.clone();
    bad_kind[2 + 8 + 1 + 28] = 9;
    assert!(wire::decode(&bad_kind).is_err());
    let diff = EventKind::ProcessTreeObserved(tree(vec![descendant(
        50,
        ProcessOrigin::Tool,
        Some("x"),
        false,
    )]));
    let bytes = wire::encode(&Event { at: 1, kind: diff }).unwrap();
    for cut in 0..bytes.len() {
        assert!(wire::decode(&bytes[..cut]).is_err(), "cut {cut}");
    }
}

fn board() -> Switchboard {
    common::default_config();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid: AGENT,
            ppid: 1,
            tty: 1,
            harness: Harness::Claude,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 7,
            boot: 9,
            parent: None,
        }),
    });
    board.apply(Event {
        at: 100,
        kind: EventKind::Hook(Hook {
            key: Some(agent()),
            session: "s".into(),
            writer: String::new(),
            correlation: None,
            action: Action::RunStart,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    });
    board
}

fn new_kinds() -> Vec<EventKind> {
    vec![
        EventKind::TaskStarted(TaskDeclared {
            key: None,
            ..declared(
                TaskId::Harness("bg".into()),
                TaskKind::Process,
                Some("x"),
                None,
            )
        }),
        EventKind::TaskEnded {
            key: None,
            session: "s".into(),
            id: TaskId::Harness("bg".into()),
            reason: EndReason::Exited,
        },
        EventKind::TaskSnapshot {
            key: None,
            session: "s".into(),
            tasks: vec![],
        },
        EventKind::ProcessTreeObserved(tree(vec![])),
    ]
}

#[test]
fn should_journal_each_new_task_kind_when_it_is_applied() {
    let mut board = board();
    let mut entries = Vec::new();
    for (n, kind) in new_kinds().into_iter().enumerate() {
        assert!(journal::kept(&kind));
        let changed = journal::apply(
            &mut board,
            Event {
                at: 200 + n as i64,
                kind,
            },
            &mut entries,
        );
        assert!(!changed);
        assert_eq!(entries.len(), n + 1);
        assert!(wire::encode(&entries[n].1).is_ok());
    }
}

#[test]
fn should_file_a_process_tree_observed_under_its_harness_agent_when_journaling() {
    let mut board = Switchboard::new();
    let mut entries = Vec::new();
    journal::apply(
        &mut board,
        Event {
            at: 5,
            kind: EventKind::ProcessTreeObserved(tree(vec![])),
        },
        &mut entries,
    );
    assert_eq!(entries[0].0, Some(agent()));
}

#[test]
fn should_resolve_a_task_started_with_no_key_by_its_session_when_journaling() {
    let mut board = board();
    let mut entries = Vec::new();
    let kind = new_kinds().remove(0);
    journal::apply(&mut board, Event { at: 300, kind }, &mut entries);
    assert_eq!(entries[0].0, Some(agent()));
    let tasks = &board.agents().next().unwrap().spans.tasks;
    assert!(tasks.task(&TaskId::Harness("bg".into())).is_some());
    let stray = EventKind::TaskStarted(TaskDeclared {
        key: None,
        session: "other".into(),
        ..declared(TaskId::Harness("y".into()), TaskKind::Process, None, None)
    });
    journal::apply(
        &mut board,
        Event {
            at: 301,
            kind: stray,
        },
        &mut entries,
    );
    assert_eq!(entries[1].0, None);
}

#[cfg(unix)]
async fn receive(rx: &mut tokio::sync::mpsc::Receiver<Event>) -> Event {
    tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

#[cfg_attr(
    windows,
    ignore = "WINDOWS-TODO(W2): ipc::datagram_pair is unsupported"
)]
#[tokio::test]
async fn should_accept_task_started_and_task_snapshot_when_they_arrive_over_the_collector_socket() {
    let (client, server) = switchboard::ipc::datagram_pair().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let task = tokio::spawn(switchboard::collector::run(
        server,
        tx,
        tokio::sync::mpsc::channel(16).0,
    ));
    for kind in new_kinds().into_iter().take(3) {
        let bytes = wire::encode(&Event { at: 10, kind }).unwrap();
        client.send(&bytes).await.unwrap();
        assert_eq!(wire::encode(&receive(&mut rx).await).unwrap(), bytes);
    }
    task.abort();
}

#[cfg_attr(
    windows,
    ignore = "WINDOWS-TODO(W2): ipc::datagram_pair is unsupported"
)]
#[tokio::test]
async fn should_reject_process_tree_observed_when_it_arrives_over_the_collector_socket() {
    let (client, server) = switchboard::ipc::datagram_pair().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let task = tokio::spawn(switchboard::collector::run(
        server,
        tx,
        tokio::sync::mpsc::channel(16).0,
    ));
    let tree = wire::encode(&Event {
        at: 10,
        kind: EventKind::ProcessTreeObserved(tree(vec![])),
    })
    .unwrap();
    client.send(&tree).await.unwrap();
    let after = wire::encode(&Event {
        at: 11,
        kind: new_kinds().remove(1),
    })
    .unwrap();
    client.send(&after).await.unwrap();
    assert_eq!(wire::encode(&receive(&mut rx).await).unwrap(), after);
    task.abort();
}
