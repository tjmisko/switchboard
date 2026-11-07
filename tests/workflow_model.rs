mod common;

use switchboard::{
    Harness, Process, Switchboard,
    events::{Action, ChildObservation, Event, EventKind, Hook},
    process::ProcessKey,
    view::{History, Window},
    workflows::{Run, Worker},
};
use serde_json::Value;

const KEY: ProcessKey = ProcessKey {
    pid: 42,
    starttime: 1,
    boot: 1,
};

fn root(action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(KEY),
            session: "s".into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
        }),
    }
}

fn board() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid: KEY.pid,
            ppid: 1,
            tty: 5,
            harness: Harness::Claude,
            cwd: Some("/tmp/project".into()),
            state: procfs::process::ProcState::Sleeping,
            starttime: KEY.starttime,
            boot: KEY.boot,
        }),
    });
    board.apply(root(Action::RunEnd, 2));
    board
}

fn workflow(at: i64, end: Option<i64>) -> Event {
    Event {
        at,
        kind: EventKind::WorkflowObserved {
            key: KEY,
            run: Run {
                session: "s".into(),
                id: "wf_x".into(),
                label: "build-and-review".into(),
                start: 10,
                last_activity: at,
                end,
                status: if end.is_some() {
                    "completed"
                } else {
                    "running"
                }
                .into(),
            },
        },
    }
}

fn worker(id: &str, start: i64, end: Option<i64>, phase: &str) -> Event {
    Event {
        at: end.unwrap_or(start),
        kind: EventKind::WorkerObserved {
            child: ChildObservation {
                key: KEY,
                session: "s".into(),
                id: id.into(),
                label: "workflow-subagent".into(),
                start,
                last_activity: end.unwrap_or(start),
                end,
            },
            worker: Worker {
                session: "s".into(),
                id: id.into(),
                workflow: "wf_x".into(),
                description: format!("{phase}:task"),
                phase: phase.into(),
            },
        },
    }
}

fn history(board: &Switchboard, at: i64) -> History {
    History {
        version: 1,
        generated_at: at,
        agents: board.agents().cloned().collect(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    }
}

fn draw(board: &Switchboard, end: i64) -> Value {
    switchboard::view::envelope(history(board, end), &Window::utc(0, end).unwrap())
}

#[test]
fn parent_can_work_and_return_to_delegating_without_ending_the_workflow() {
    let mut board = board();
    board.apply(workflow(10, None));
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    assert_eq!(
        board
            .agents()
            .next()
            .unwrap()
            .spans
            .explain()
            .deciding
            .unwrap()
            .kind,
        "workflow"
    );
    board.apply(root(Action::RunStart, 20));
    assert_eq!(board.agents().next().unwrap().spans.status(), 1);
    board.apply(root(Action::RunEnd, 30));
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    assert!(
        board.agents().next().unwrap().spans.workflows["wf_x"]
            .end
            .is_none()
    );
    board.apply(workflow(80, Some(80)));
    assert_eq!(board.agents().next().unwrap().spans.status(), 2);
    let spans = &board.agents().next().unwrap().spans;
    let runs: Vec<_> = spans
        .settled
        .iter()
        .chain(&spans.hot)
        .filter(|r| r.start >= 10)
        .map(|r| (r.start, r.end, r.status))
        .collect();
    assert_eq!(
        runs,
        [
            (10, Some(20), 4),
            (20, Some(30), 1),
            (30, Some(80), 4),
            (80, None, 2)
        ]
    );
    assert!(spans.children.is_empty());
    assert!(spans.activity.iter().all(|s| !s.writer.starts_with("wf_")));
    assert!(board.take_closed().is_empty());
    let data = draw(&board, 100);
    assert_eq!(data["lanes"][0]["workflows"][0]["status"], "completed");
    assert!(data["lanes"][0]["children"].as_array().unwrap().is_empty());
}

#[test]
fn idle_pane_status_does_not_hide_a_running_workflow_or_parent_work() {
    let mut board = board();
    board.apply(Event {
        at: 5,
        kind: EventKind::HerdrStatus([(5, 2)].into()),
    });
    board.apply(workflow(10, None));
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    board.apply(root(Action::RunStart, 20));
    assert_eq!(board.agents().next().unwrap().spans.status(), 1);
    board.apply(root(Action::RunEnd, 30));
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    board.apply(Event {
        at: 40,
        kind: EventKind::HerdrStatus([(5, 3)].into()),
    });
    assert_eq!(board.agents().next().unwrap().spans.status(), 3);
}

#[test]
fn workers_keep_their_workflow_and_labels_through_wire_and_saved_history() {
    let path = common::temp("workflow-model-history").join("history.sqlite");
    let mut db = switchboard::history::open(&path).unwrap();
    let mut board = board();
    for event in [
        workflow(10, None),
        worker("impl", 20, Some(60), "Implement"),
        worker("review", 65, Some(75), "Verify"),
        workflow(80, Some(80)),
        Event {
            at: 100,
            kind: EventKind::ProcessDeath(KEY),
        },
    ] {
        let event = switchboard::wire::decode(&switchboard::wire::encode(&event).unwrap()).unwrap();
        board.apply(event);
    }
    switchboard::history::write(&mut db, &board.take_closed()).unwrap();
    switchboard::history::write_settled(&mut db, &board.take_settled()).unwrap();
    let stored = switchboard::history::read_stored(&db, 0, 200).unwrap();
    assert_eq!(stored.workflows.len(), 1);
    assert_eq!(stored.workflows[0].status, "completed");
    assert_eq!(stored.workers.len(), 2);
    assert_eq!(stored.children.len(), 2);
    let data = switchboard::view::envelope_stored(
        history(&Switchboard::new(), 200),
        &Window::utc(0, 200).unwrap(),
        &stored,
    );
    let lane = &data["lanes"][0];
    assert_eq!(lane["workflows"][0]["name"], "build-and-review");
    let children = lane["children"].as_array().unwrap();
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["workflow_id"], "wf_x");
    assert_eq!(children[0]["description"], "Implement:task");
    assert_eq!(children[1]["phase"], "Verify");
    assert_eq!(children[0]["activity"][0], serde_json::json!([20, 40]));
}

#[test]
fn replaying_legacy_workflow_children_keeps_status_without_creating_work() {
    let mut board = board();
    let event = Event {
        at: 10,
        kind: EventKind::ChildObserved(ChildObservation {
            key: KEY,
            session: "s".into(),
            id: "wf_old".into(),
            label: "old-workflow".into(),
            start: 10,
            last_activity: 10,
            end: None,
        }),
    };
    let mut entries = Vec::new();
    switchboard::journal::apply(&mut board, event, &mut entries);
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    assert!(board.agents().next().unwrap().spans.children.is_empty());
    assert!(
        draw(&board, 100)["lanes"][0]["children"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn legacy_saved_workflows_become_workflow_records_without_losing_worker_history() {
    let path = common::temp("workflow-model-migrate").join("history.sqlite");
    let mut db = switchboard::history::open(&path).unwrap();
    switchboard::history::write(
        &mut db,
        &[switchboard::children::Closed {
            session: "s".into(),
            id: "wf_old".into(),
            label: "old-workflow".into(),
            start: 10,
            end: 100,
            suspect: false,
        }],
    )
    .unwrap();
    db.pragma_update(None, "user_version", 6).unwrap();
    drop(db);
    let db = switchboard::history::open(&path).unwrap();
    let stored = switchboard::history::read_stored(&db, 0, 200).unwrap();
    assert!(stored.children.is_empty());
    assert_eq!(stored.workflows[0].id, "wf_old");
    assert_eq!(stored.workflows[0].end, Some(100));
}

#[test]
fn stale_backfill_cannot_close_a_live_run_but_expiry_is_persisted() {
    let mut board = board();
    board.apply(workflow(10, None));
    let mut stale = match workflow(10, Some(10)).kind {
        EventKind::WorkflowObserved { run, .. } => run,
        _ => unreachable!(),
    };
    stale.status = "unknown".into();
    board.apply(Event {
        at: 11,
        kind: EventKind::WorkflowObserved {
            key: KEY,
            run: stale,
        },
    });
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    board.apply(Event {
        at: 120_010,
        kind: EventKind::Tick,
    });
    assert_eq!(board.agents().next().unwrap().spans.status(), 2);
    let path = common::temp("workflow-model-expire").join("history.sqlite");
    let mut db = switchboard::history::open(&path).unwrap();
    switchboard::history::write_settled(&mut db, &board.take_settled()).unwrap();
    let stored = switchboard::history::read_stored(&db, 0, 200_000).unwrap();
    assert_eq!(stored.workflows[0].status, "stalled");
    assert_eq!(stored.workflows[0].end, Some(120_010));
}

#[test]
fn resumed_workflows_keep_their_identity_and_parent_work_across_midnight() {
    let mut board = board();
    board.apply(workflow(10, Some(10)));
    board.apply(workflow(86_399_000, None));
    board.apply(root(Action::RunStart, 86_399_500));
    board.apply(root(Action::RunEnd, 86_400_500));
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    let window = Window::utc(86_400_000, 86_401_000).unwrap();
    let data = switchboard::view::envelope(history(&board, window.end), &window);
    assert_eq!(data["lanes"][0]["workflows"][0]["id"], "wf_x");
    assert_eq!(data["lanes"][0]["workflows"][0]["start"], 0);
    assert_eq!(
        data["lanes"][0]["segments"],
        serde_json::json!([[500, 1], [null, 4]])
    );
}

#[test]
fn known_implementers_keep_work_credit_when_their_transcript_exceeds_three_hours() {
    let mut board = board();
    board.apply(workflow(10, None));
    board.apply(worker("impl", 20, Some(4 * 3600000), "Implement"));
    let data = draw(&board, 5 * 3600000);
    assert_eq!(data["lanes"][0]["children"][0]["suspect"], false);
}

#[tokio::test]
async fn collector_accepts_workflow_and_worker_events_from_backfill() {
    let (server, client) = tokio::net::UnixDatagram::pair().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(2);
    let task = tokio::spawn(switchboard::collector::run(server, tx));
    for event in [
        workflow(10, None),
        worker("impl", 20, Some(60), "Implement"),
    ] {
        client
            .send(&switchboard::wire::encode(&event).unwrap())
            .await
            .unwrap();
        let received = tokio::time::timeout(std::time::Duration::from_secs(1), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            switchboard::wire::encode(&event).unwrap(),
            switchboard::wire::encode(&received).unwrap()
        );
    }
    task.abort();
}
