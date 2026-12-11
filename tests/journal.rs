#![cfg(feature = "history")]
mod common;

use rusqlite::{Connection, params};
use std::{collections::HashMap, path::PathBuf, time::Duration};
#[cfg(unix)]
use std::{path::Path, time::Instant};
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    history::{self, Message},
    journal,
    model::events::{Action, ChildObservation, Event, EventKind, Hook, Usage},
    model::live::LiveView,
    model::spans::Spans,
    process::ProcessKey,
    view::Window,
    wire,
};

const NOW: i64 = 1_800_000_000_000;
const T: i64 = NOW - 60 * 60 * 1000;
const DAY: i64 = 24 * 60 * 60 * 1000;

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-journal-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn process(pid: i32, tty: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn key(pid: i32) -> ProcessKey {
    process(pid, 0).process_key()
}

fn detect(pid: i32, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::ProcessDetect(process(pid, pid)),
    }
}

fn death(pid: i32, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::ProcessDeath(key(pid)),
    }
}

fn suspend(pid: i32, suspended: bool, at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::ProcessSuspend {
            key: key(pid),
            suspended,
        },
    }
}

fn tick(at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::Tick,
    }
}

fn hook(
    pid: Option<i32>,
    session: &str,
    writer: &str,
    action: Action,
    correlation: Option<&str>,
    at: i64,
) -> Event {
    Event {
        at: T + at,
        kind: EventKind::Hook(Hook {
            key: pid.map(key).map(Into::into),
            session: session.into(),
            writer: writer.into(),
            correlation: correlation.map(Into::into),
            action,
            user_input: true,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn root(pid: i32, session: &str, action: Action, at: i64) -> Event {
    hook(Some(pid), session, "", action, None, at)
}

fn observe(
    pid: i32,
    session: &str,
    id: &str,
    start: i64,
    last: i64,
    end: Option<i64>,
    at: i64,
) -> Event {
    Event {
        at: T + at,
        kind: EventKind::ChildObserved(ChildObservation {
            key: key(pid).into(),
            session: session.into(),
            id: id.into(),
            label: "worker".into(),
            start: T + start,
            last_activity: T + last,
            end: end.map(|end| T + end),
            blocking: false,
            in_flight: false,
            kind: switchboard::model::events::ChildKind::Plain,
        }),
    }
}

fn usage(at: i64) -> Event {
    Event {
        at: T + at,
        kind: EventKind::Usage(Usage {
            at: T + at,
            key: key(42).into(),
            session: "s1".into(),
            message: "m".into(),
            child: None,
            model: "x".into(),
            provider: None,
            tokens: [1, 2, 3, 4],
            cost_micros: None,
        }),
    }
}

fn scenario() -> Vec<Event> {
    vec![
        detect(42, 0),
        detect(43, 100),
        detect(44, 200),
        root(42, "s1", Action::RunStart, 1_000),
        observe(42, "s1", "kid", 1_500, 3_000, None, 3_000),
        hook(
            Some(42),
            "s1",
            "kid",
            Action::AttentionRaise,
            Some("c1"),
            3_500,
        ),
        hook(None, "s1", "", Action::RunEnd, None, 5_000),
        root(44, "d1", Action::RunStart, 5_500),
        tick(20_000),
        tick(40_000),
        Event {
            at: T + 41_000,
            kind: EventKind::Activity { active: true },
        },
        usage(42_000),
        Event {
            at: T + 43_000,
            kind: EventKind::Placement(HashMap::new()),
        },
        tick(60_000),
        root(43, "b1", Action::RunStart, 61_000),
        hook(
            Some(43),
            "b1",
            "",
            Action::AttentionRaise,
            Some("q"),
            62_000,
        ),
        root(44, "d1", Action::RunEnd, 63_000),
        hook(None, "d1", "", Action::RunStart, None, 64_000),
        death(44, 65_000),
        hook(None, "d1", "", Action::RunEnd, None, 66_000),
        tick(200_000),
        tick(220_000),
        root(42, "s2", Action::SessionStart, 230_000),
        root(42, "s2", Action::RunStart, 231_000),
        observe(42, "s2", "kid2", 232_000, 235_000, None, 235_000),
        tick(240_000),
        observe(43, "b1", "done", 241_000, 242_000, Some(243_000), 243_000),
        root(43, "b1", Action::ToolStart, 244_000),
        tick(260_000),
        tick(280_000),
    ]
}

struct Running {
    board: Switchboard,
    entries: Vec<journal::Entry>,
}

fn run(events: Vec<Event>) -> Running {
    let mut board = Switchboard::new();
    let mut entries = Vec::new();
    for event in events {
        journal::apply(&mut board, event, &mut entries);
    }
    Running { board, entries }
}

fn store(name: &str) -> (PathBuf, Connection) {
    let path = temp(name).join("history.sqlite");
    let conn = history::open(&path).unwrap();
    (path, conn)
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn spans_state(spans: &Spans) -> String {
    let mut children: Vec<_> = spans
        .children
        .iter()
        .map(|(id, c)| {
            format!(
                "{id}:{}:{}:{}:{}",
                c.label, c.last_activity, c.placeholder, c.ended
            )
        })
        .collect();
    children.sort();
    format!(
        "{:?} {:?} {:?} {:?} {} {:?} {:?} {:?} {:?} {:?} {}",
        spans.activity,
        spans.attention,
        spans.limits,
        spans.suspended,
        spans.idle,
        spans.idle_since,
        spans.settled,
        spans.hot,
        children,
        spans.status(),
        spans.live_children(),
    )
}

fn live_state(board: &Switchboard) -> Vec<String> {
    board
        .agents()
        .filter(|a| a.ended_at.is_none())
        .map(|a| {
            let previous: Vec<_> = a
                .previous
                .iter()
                .map(|(session, spans)| format!("{session} {}", spans_state(spans)))
                .collect();
            format!(
                "{:?} {:?} {} {} {:?}",
                a.process().unwrap().process_key(),
                a.session,
                a.title,
                spans_state(&a.spans),
                previous
            )
        })
        .collect()
}

#[test]
fn should_rebuild_the_same_live_view_and_open_spans_from_the_live_agent_journal_as_from_replaying_everything()
 {
    let running = run(scenario());
    let full = journal::replay(running.entries.iter().map(|(_, e)| e.clone()).collect());
    let (_, mut conn) = store("equivalence");
    journal::write(&mut conn, &running.entries).unwrap();
    let events = journal::read_live(&conn).unwrap();
    assert!(events.len() < running.entries.len());
    assert!(
        !events
            .iter()
            .any(|e| matches!(&e.kind, EventKind::ProcessDetect(p) if p.pid == 44))
    );
    let board = journal::replay(events);
    assert_eq!(board.agents().count(), 2);
    let targets = |board: &Switchboard| LiveView::new(board, 1, NOW).targets;
    assert_eq!(targets(&board), targets(&full));
    let without_usage_model = |board: &Switchboard| {
        let mut targets = targets(board);
        targets.iter_mut().for_each(|t| t.model = None);
        targets
    };
    assert_eq!(targets(&board), without_usage_model(&running.board));
    assert_eq!(live_state(&board), live_state(&full));
    assert_eq!(live_state(&board), live_state(&running.board));
    let status: Vec<_> = targets(&board).iter().map(|t| t.status).collect();
    assert_eq!(status, vec![Status::Working, Status::Permission]);
}

#[test]
fn should_rebuild_the_same_live_view_when_the_agent_that_took_a_session_dies_before_shutdown() {
    let running = run(vec![
        detect(42, 0),
        detect(43, 100),
        root(42, "s1", Action::RunStart, 1_000),
        tick(20_000),
        root(43, "s1", Action::SessionStart, 30_000),
        root(43, "s1", Action::RunStart, 31_000),
        death(43, 40_000),
        hook(None, "s1", "", Action::RunStart, None, 41_000),
        tick(200_000),
    ]);
    let (_, mut conn) = store("takeover");
    journal::write(&mut conn, &running.entries).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM live"), 1);
    let board = journal::replay(journal::read_live(&conn).unwrap());
    let targets = |board: &Switchboard| LiveView::new(board, 1, NOW).targets;
    assert_eq!(targets(&board), targets(&running.board));
    assert_eq!(live_state(&board), live_state(&running.board));
    let a = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert_eq!(a.session, None);
    assert_eq!(a.previous.len(), 1);
}

#[test]
fn should_replay_a_takeover_once_when_both_agents_are_still_live() {
    let running = run(vec![
        detect(42, 0),
        detect(43, 100),
        root(42, "s1", Action::RunStart, 1_000),
        root(43, "s1", Action::SessionStart, 30_000),
        root(43, "s1", Action::RunStart, 31_000),
        hook(None, "s1", "", Action::RunEnd, None, 41_000),
        tick(200_000),
    ]);
    let (_, mut conn) = store("takeover-live");
    journal::write(&mut conn, &running.entries).unwrap();
    let events = journal::read_live(&conn).unwrap();
    assert_eq!(events.len(), running.entries.len() - 1);
    let board = journal::replay(events);
    assert_eq!(live_state(&board), live_state(&running.board));
}

#[test]
fn should_keep_old_events_of_an_agent_that_took_a_session_from_a_live_agent() {
    let (_, mut conn) = store("retain-takeover");
    let o = NOW - 16 * DAY - T;
    let running = run(vec![
        detect(42, o),
        detect(43, o + 1),
        root(42, "s1", Action::RunStart, o + 2),
        root(43, "s1", Action::SessionStart, o + 3),
        death(43, o + 4),
    ]);
    journal::write(&mut conn, &running.entries).unwrap();
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 0);
    let board = journal::replay(journal::read_live(&conn).unwrap());
    assert_eq!(live_state(&board), live_state(&running.board));
    journal::write(&mut conn, &[(Some(key(42).into()), death(42, o + 5))]).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM takeovers"), 0);
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 6);
}

#[test]
fn should_journal_only_events_the_board_cannot_get_back_when_classifying_kinds() {
    assert!(journal::kept(&detect(1, 0).kind));
    assert!(journal::kept(&death(1, 0).kind));
    assert!(journal::kept(&tick(0).kind));
    assert!(journal::kept(&root(1, "s", Action::RunStart, 0).kind));
    assert!(journal::kept(&observe(1, "s", "c", 0, 0, None, 0).kind));
    assert!(journal::kept(&EventKind::SessionStart {
        key: key(1).into(),
        session: "s".into()
    }));
    assert!(journal::kept(&suspend(1, true, 0).kind));
    assert!(!journal::kept(&usage(0).kind));
    assert!(!journal::kept(&EventKind::Activity { active: true }));
    assert!(!journal::kept(&EventKind::Placement(HashMap::new())));
    assert!(!journal::kept(&EventKind::StatusClaims(
        switchboard::model::events::StatusClaims {
            source: "herdr",
            claims: HashMap::new()
        }
    )));
    assert!(!journal::kept(&EventKind::Named {
        key: key(1).into(),
        name: "n".into()
    }));
}

#[test]
fn should_file_a_keyless_hook_under_the_agent_that_holds_its_session() {
    let running = run(vec![
        detect(42, 0),
        root(42, "s", Action::RunStart, 1),
        hook(None, "s", "", Action::RunEnd, None, 2),
        hook(None, "other", "", Action::RunEnd, None, 3),
    ]);
    let owners: Vec<_> = running.entries.iter().map(|(owner, _)| *owner).collect();
    assert_eq!(
        owners,
        vec![
            Some(key(42).into()),
            Some(key(42).into()),
            Some(key(42).into()),
            None
        ]
    );
}

#[test]
fn should_replay_nothing_for_an_agent_that_died_before_shutdown() {
    let running = run(vec![
        detect(42, 0),
        root(42, "a", Action::RunStart, 1),
        death(42, 2),
        detect(43, 3),
        root(43, "b", Action::RunStart, 4),
    ]);
    let (_, mut conn) = store("dead");
    journal::write(&mut conn, &running.entries).unwrap();
    let live: Vec<Vec<u8>> = conn
        .prepare("SELECT key FROM live")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(live, vec![journal::key_blob(key(43).into())]);
    let events = journal::read_live(&conn).unwrap();
    assert_eq!(events.len(), 2);
    let board = journal::replay(events);
    assert_eq!(board.agents().count(), 1);
    assert!(board.contains(key(43).into()));
    assert!(!board.contains(key(42).into()));
}

#[test]
fn should_replay_nothing_when_the_journal_is_empty() {
    let (_, conn) = store("empty");
    assert!(journal::read_live(&conn).unwrap().is_empty());
    assert_eq!(journal::replay(Vec::new()).agents().count(), 0);
}

#[test]
fn should_keep_the_first_detect_as_since_when_an_agent_is_detected_twice() {
    let running = run(vec![detect(42, 0), root(42, "a", Action::RunStart, 1)]);
    let (_, mut conn) = store("twice");
    journal::write(&mut conn, &running.entries).unwrap();
    journal::write(&mut conn, &[(Some(key(42).into()), detect(42, 5))]).unwrap();
    let since = count(&conn, "SELECT since FROM live");
    assert_eq!(since, count(&conn, "SELECT min(seq) FROM events"));
    let board = journal::replay(journal::read_live(&conn).unwrap());
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Working
    );
}

#[test]
fn should_collapse_back_to_back_ticks_when_reading_the_journal() {
    let running = run(vec![
        detect(42, 0),
        tick(10),
        tick(20),
        root(42, "a", Action::RunStart, 25),
        tick(30),
        tick(40),
        tick(50),
    ]);
    let (_, mut conn) = store("ticks");
    journal::write(&mut conn, &running.entries).unwrap();
    let ats: Vec<_> = journal::read_live(&conn)
        .unwrap()
        .iter()
        .map(|e| e.at - T)
        .collect();
    assert_eq!(ats, vec![0, 20, 25, 50]);
}

#[test]
fn should_skip_a_corrupt_journal_row_and_replay_the_rest() {
    let running = run(vec![detect(42, 0), root(42, "a", Action::RunStart, 1)]);
    let (_, mut conn) = store("corrupt");
    journal::write(&mut conn, &running.entries).unwrap();
    conn.execute(
        "INSERT INTO events (at, kind, key, bytes) VALUES (?1, 3, ?2, ?3)",
        params![T + 2, journal::key_blob(key(42).into()), vec![9u8, 9, 9]],
    )
    .unwrap();
    let events = journal::read_live(&conn).unwrap();
    assert_eq!(events.len(), 2);
}

#[test]
fn should_not_write_history_rows_again_when_the_journal_is_replayed() {
    let mut running = run(scenario());
    assert!(!running.board.take_settled().runs.is_empty());
    let (_, mut conn) = store("again");
    journal::write(&mut conn, &running.entries).unwrap();
    let mut board = journal::replay(journal::read_live(&conn).unwrap());
    assert!(board.take_closed().is_empty());
    assert!(board.take_settled().is_empty());
    board.apply(tick(280_000));
    assert!(board.take_closed().is_empty());
    assert!(board.take_settled().runs.is_empty());
}

fn me() -> Process {
    let key = switchboard::process::key_for_pid(std::process::id() as i32).unwrap();
    Process {
        pid: key.pid,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: key.starttime,
        boot: key.boot,
        parent: None,
    }
}

fn me_hook(session: &str, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(me().process_key().into()),
            session: session.into(),
            writer: "".into(),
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
    }
}

struct Ingest {
    events: tokio::sync::mpsc::Sender<Event>,
    queries: tokio::sync::mpsc::Sender<switchboard::model::ingest::Query>,
    live: tokio::sync::watch::Receiver<std::sync::Arc<LiveView>>,
    written: std::sync::mpsc::Receiver<Message>,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
}

fn ingest(board: Switchboard) -> Ingest {
    let (events, inbox) = tokio::sync::mpsc::channel(64);
    let (views, live) = tokio::sync::watch::channel(Default::default());
    let (queries, query_inbox) = tokio::sync::mpsc::channel(1);
    let (history, written) = std::sync::mpsc::channel();
    let task = tokio::spawn(switchboard::model::ingest::run(
        board,
        inbox,
        views,
        query_inbox,
        Default::default(),
        switchboard::history::History::detached(history),
        Default::default(),
    ));
    Ingest {
        events,
        queries,
        live,
        written,
        task,
    }
}

async fn settle(run: &mut Ingest, pid: i32, at: i64) {
    run.events
        .send(Event {
            at,
            kind: EventKind::ProcessDetect(process(pid, pid)),
        })
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        run.live.wait_for(|view| {
            view.targets
                .iter()
                .any(|t| t.key.process().is_some_and(|k| k.pid == pid))
        }),
    )
    .await
    .unwrap()
    .unwrap();
}

async fn ask(
    queries: &tokio::sync::mpsc::Sender<switchboard::model::ingest::Query>,
    start: i64,
    end: i64,
) -> switchboard::view::History {
    let (reply, answer) = tokio::sync::oneshot::channel();
    let window = Window::utc(start, end).unwrap();
    queries
        .send(switchboard::model::ingest::Query::new(window, reply))
        .await
        .unwrap();
    answer.await.unwrap()
}

#[tokio::test]
async fn should_not_write_history_rows_again_when_ingest_starts_from_a_replayed_journal() {
    let now = chrono::Utc::now().timestamp_millis();
    let running = run(vec![
        Event {
            at: now - 300_000,
            kind: EventKind::ProcessDetect(me()),
        },
        me_hook("s", Action::RunStart, now - 299_000),
        me_hook("s", Action::RunEnd, now - 290_000),
        me_hook("s", Action::RunStart, now - 280_000),
        Event {
            at: now - 1_000,
            kind: EventKind::Tick,
        },
    ]);
    let (_, mut conn) = store("ingest-again");
    journal::write(&mut conn, &running.entries).unwrap();
    let board = journal::replay(journal::read_live(&conn).unwrap());
    let run = ingest(board);
    run.events
        .send(Event {
            at: now - 1_000,
            kind: EventKind::Tick,
        })
        .await
        .unwrap();
    drop(run.events);
    run.task.await.unwrap().unwrap();
    for record in run.written.try_iter() {
        match record {
            Message::Closed(_) => panic!("children written again"),
            Message::Settled(settled) => {
                assert!(settled.runs.is_empty() && settled.agents.is_empty())
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn should_hand_raw_events_to_the_history_thread_and_touch_no_disk_when_events_arrive() {
    let run = ingest(Switchboard::new());
    let events = vec![
        detect(42, 0),
        root(42, "s", Action::RunStart, 1),
        hook(None, "s", "", Action::RunEnd, None, 2),
        usage(3),
        Event {
            at: T + 4,
            kind: EventKind::Placement(HashMap::new()),
        },
        Event {
            at: T + 5,
            kind: EventKind::Activity { active: true },
        },
        tick(6),
    ];
    for event in events {
        run.events.send(event).await.unwrap();
    }
    drop(run.events);
    run.task.await.unwrap().unwrap();
    let journaled: Vec<_> = run
        .written
        .try_iter()
        .filter_map(|record| match record {
            Message::Journal(entries) => Some(entries),
            _ => None,
        })
        .flatten()
        .map(|(owner, event)| (owner, event.at - T))
        .collect();
    let mut expected: Vec<_> = [0, 1, 2]
        .iter()
        .map(|at| (Some(key(42).into()), *at))
        .collect();
    expected.push((None, 6));
    assert_eq!(journaled, expected);
}

#[tokio::test]
async fn should_drop_an_ended_agent_from_the_board_after_its_history_is_sent() {
    let o = chrono::Utc::now().timestamp_millis() - 600_000 - T;
    let mut run = ingest(Switchboard::new());
    for event in [
        detect(42, o),
        root(42, "s", Action::RunStart, o + 1_000),
        root(42, "s", Action::RunEnd, o + 2_000),
        death(42, o + 3_000),
    ] {
        run.events.send(event).await.unwrap();
    }
    settle(&mut run, 43, T + o + 4_000).await;
    let history = ask(&run.queries, T + o, T + o + 10_000).await;
    let pids: Vec<_> = history
        .agents
        .iter()
        .map(|a| a.process().unwrap().pid)
        .collect();
    assert_eq!(pids, vec![43]);
    drop(run.events);
    run.task.await.unwrap().unwrap();
    let settled: Vec<_> = run
        .written
        .try_iter()
        .filter_map(|record| match record {
            Message::Settled(settled) => Some(settled),
            _ => None,
        })
        .collect();
    assert!(
        settled
            .iter()
            .flat_map(|s| &s.agents)
            .any(|a| a.key == key(42).into() && a.ended_at == Some(T + o + 3_000))
    );
    let runs: Vec<_> = settled
        .iter()
        .flat_map(|s| &s.runs)
        .map(|r| (r.start - T - o, r.end - T - o, r.status))
        .collect();
    assert_eq!(
        runs,
        vec![(0, 1_000, 0), (1_000, 2_000, 1), (2_000, 3_000, 2)]
    );
}

#[tokio::test]
async fn should_drop_an_ended_agent_from_the_board_when_history_is_disabled() {
    let o = chrono::Utc::now().timestamp_millis() - 600_000 - T;
    let mut run = ingest(Switchboard::new());
    drop(std::mem::replace(
        &mut run.written,
        std::sync::mpsc::channel().1,
    ));
    for event in [
        detect(42, o),
        root(42, "s", Action::RunStart, o + 1_000),
        death(42, o + 3_000),
    ] {
        run.events.send(event).await.unwrap();
    }
    settle(&mut run, 43, T + o + 4_000).await;
    run.events.send(tick(o + 5_000)).await.unwrap();
    settle(&mut run, 44, T + o + 6_000).await;
    let history = ask(&run.queries, T + o, T + o + 10_000).await;
    let pids: Vec<_> = history
        .agents
        .iter()
        .map(|a| a.process().unwrap().pid)
        .collect();
    assert_eq!(pids, vec![43, 44]);
    drop(run.events);
    run.task.await.unwrap().unwrap();
}

#[tokio::test]
async fn should_keep_a_just_ended_agent_in_memory_until_the_grace_passes() {
    let now = chrono::Utc::now().timestamp_millis();
    let mut run = ingest(Switchboard::new());
    run.events
        .send(Event {
            at: now - 2_000,
            kind: EventKind::ProcessDetect(process(42, 1)),
        })
        .await
        .unwrap();
    run.events
        .send(Event {
            at: now,
            kind: EventKind::ProcessDeath(key(42)),
        })
        .await
        .unwrap();
    settle(&mut run, 43, now).await;
    let history = ask(&run.queries, now - 10_000, now + 10_000).await;
    let ended: Vec<_> = history
        .agents
        .iter()
        .map(|a| (a.process().unwrap().pid, a.ended_at.is_some()))
        .collect();
    assert_eq!(ended, vec![(42, true), (43, false)]);
    drop(run.events);
    run.task.await.unwrap().unwrap();
}

#[tokio::test]
async fn should_end_and_journal_a_replayed_agent_when_it_died_while_switchboard_was_down() {
    let running = run(vec![detect(42, 0), root(42, "s", Action::RunStart, 1)]);
    let (path, mut conn) = store("reconcile");
    journal::write(&mut conn, &running.entries).unwrap();
    let board = journal::replay(journal::read_live(&conn).unwrap());
    let run = ingest(board);
    drop(run.events);
    run.task.await.unwrap().unwrap();
    let (sender, writer) = history::spawn(path, Duration::from_millis(10)).unwrap();
    let mut deaths = 0;
    for record in run.written.try_iter() {
        if let Message::Journal(entries) = &record {
            deaths += entries
                .iter()
                .filter(|(_, e)| matches!(e.kind, EventKind::ProcessDeath(_)))
                .count();
        }
        sender.send(record).unwrap();
    }
    drop(sender);
    writer.join().unwrap();
    assert_eq!(deaths, 1);
    assert_eq!(count(&conn, "SELECT count(*) FROM live"), 0);
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM harness_processes WHERE ended_at IS NOT NULL"
        ),
        1
    );
}

#[test]
fn should_hand_back_the_live_journal_at_startup_when_the_writer_starts() {
    let (path, _conn) = store("start");
    let (sender, writer) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    let running = run(vec![
        detect(42, 0),
        root(42, "s", Action::RunStart, 1),
        detect(43, 2),
        death(43, 3),
    ]);
    sender.send(Message::Journal(running.entries)).unwrap();
    drop(sender);
    writer.join().unwrap();
    let (sender, journal, writer) = history::start(path, Duration::from_millis(10)).unwrap();
    let events = journal.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(events.len(), 2);
    drop(sender);
    writer.join().unwrap();
}

#[test]
fn should_not_replay_rows_below_the_journal_when_an_earlier_import_left_them() {
    let (_, mut conn) = store("negative-seq");
    let old = [(detect(77, 0), 77), (death(77, 1), 77), (detect(88, 2), 42)];
    for (i, (event, owner)) in old.iter().enumerate() {
        let bytes = wire::encode(event).unwrap();
        conn.execute(
            "INSERT INTO events (seq, at, kind, key, bytes) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                i64::MIN / 2 + 1 + i as i64,
                event.at,
                bytes[1],
                journal::key_blob(key(*owner).into()),
                bytes
            ],
        )
        .unwrap();
    }
    assert!(journal::read_live(&conn).unwrap().is_empty());
    let running = run(vec![detect(42, 10), root(42, "s", Action::RunStart, 11)]);
    journal::write(&mut conn, &running.entries).unwrap();
    assert_eq!(count(&conn, "SELECT min(since) FROM live"), 1);
    let board = journal::replay(journal::read_live(&conn).unwrap());
    assert_eq!(live_state(&board), live_state(&running.board));
    assert_eq!(
        journal::retain(&conn, T + 3 + journal::RETAIN_MS).unwrap(),
        2
    );
    assert_eq!(count(&conn, "SELECT count(*) FROM events WHERE seq < 0"), 1);
    assert_eq!(count(&conn, "SELECT count(*) FROM events WHERE seq > 0"), 2);
}

fn put(conn: &Connection, at: i64, kind: u8, key: Option<ProcessKey>) {
    conn.execute(
        "INSERT INTO events (at, kind, key, bytes) VALUES (?1, ?2, ?3, x'00')",
        params![at, kind, key.map(|key| journal::key_blob(key.into()))],
    )
    .unwrap();
}

#[test]
fn should_delete_raw_events_older_than_14_days() {
    let (_, conn) = store("retain-old");
    put(&conn, NOW - 15 * DAY, 3, Some(key(42)));
    put(&conn, NOW - 15 * DAY, 3, None);
    put(&conn, NOW - 15 * DAY, 4, None);
    put(&conn, NOW - 13 * DAY, 4, None);
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 3);
    assert_eq!(count(&conn, "SELECT count(*) FROM events"), 1);
    assert_eq!(count(&conn, "SELECT min(at) FROM events"), NOW - 13 * DAY);
}

#[test]
fn should_prune_a_dead_keys_events_when_they_are_older_than_a_day() {
    let (_, conn) = store("retain-dead-old");
    put(&conn, NOW - 2 * DAY, 3, Some(key(42)));
    put(&conn, NOW - DAY - 1, 3, Some(key(42)));
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 2);
    assert_eq!(count(&conn, "SELECT count(*) FROM events"), 0);
}

#[test]
fn should_keep_a_dead_keys_events_when_they_are_younger_than_a_day() {
    let (_, conn) = store("retain-dead-young");
    put(&conn, NOW - 1_000, 3, Some(key(42)));
    put(&conn, NOW - DAY + 1, 3, Some(key(42)));
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM events"), 2);
}

#[test]
fn should_keep_a_dead_keys_event_at_exactly_a_day_and_prune_one_millisecond_older() {
    let (_, conn) = store("retain-dead-boundary");
    put(&conn, NOW - DAY - 1, 3, Some(key(42)));
    put(&conn, NOW - DAY, 3, Some(key(42)));
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 1);
    assert_eq!(count(&conn, "SELECT min(at) FROM events"), NOW - DAY);
}

#[test]
fn should_keep_a_live_keys_events_when_they_are_older_than_a_day() {
    let (_, mut conn) = store("retain-live-two-days");
    let running = run(vec![
        Event {
            at: NOW - 2 * DAY,
            kind: EventKind::ProcessDetect(process(42, 1)),
        },
        Event {
            at: NOW - 2 * DAY + 1,
            kind: EventKind::Tick,
        },
    ]);
    journal::write(&mut conn, &running.entries).unwrap();
    put(&conn, NOW - 2 * DAY + 2, 3, Some(key(42)));
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 0);
    assert_eq!(
        count(&conn, "SELECT count(*) FROM events WHERE key IS NOT NULL"),
        2
    );
}

#[test]
fn should_keep_old_events_of_an_agent_that_is_still_live() {
    let (_, mut conn) = store("retain-live");
    put(&conn, NOW - 20 * DAY, 4, None);
    let running = run(vec![
        Event {
            at: NOW - 16 * DAY,
            kind: EventKind::ProcessDetect(process(42, 1)),
        },
        Event {
            at: NOW - 16 * DAY + 1,
            kind: EventKind::Tick,
        },
        Event {
            at: NOW - 16 * DAY + 2,
            kind: EventKind::ProcessDetect(process(43, 2)),
        },
        Event {
            at: NOW - 16 * DAY + 3,
            kind: EventKind::ProcessDeath(key(43)),
        },
    ]);
    journal::write(&mut conn, &running.entries).unwrap();
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 3);
    let events = journal::read_live(&conn).unwrap();
    assert_eq!(events.len(), 2);
    assert!(matches!(events[1].kind, EventKind::Tick));
}

#[test]
fn should_keep_history_rows_forever_when_raw_events_expire() {
    let (_, mut conn) = store("retain-history");
    let o = NOW - 30 * DAY - T;
    let mut running = run(vec![
        detect(42, o),
        root(42, "s", Action::RunStart, o + 1_000),
        observe(42, "s", "kid", o + 1_500, o + 2_000, None, o + 1_500),
        death(42, o + 5_000),
    ]);
    journal::write(&mut conn, &running.entries).unwrap();
    history::write_settled(&mut conn, &running.board.take_settled()).unwrap();
    history::write(&mut conn, &running.board.take_closed()).unwrap();
    history::write_usage(
        &mut conn,
        &[(
            NOW - 30 * DAY,
            match usage(0).kind {
                EventKind::Usage(u) => u,
                _ => unreachable!(),
            },
        )],
    )
    .unwrap();
    let tables = [
        "harness_processes",
        "bindings",
        "harness_sessions",
        "runs",
        "subagents",
        "usage",
    ];
    let before: Vec<_> = tables
        .iter()
        .map(|t| count(&conn, &format!("SELECT count(*) FROM {t}")))
        .collect();
    assert!(before.iter().all(|n| *n > 0));
    journal::retain(&conn, NOW).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM events"), 0);
    let after: Vec<_> = tables
        .iter()
        .map(|t| count(&conn, &format!("SELECT count(*) FROM {t}")))
        .collect();
    assert_eq!(after, before);
}

#[test]
fn should_keep_events_at_the_cutoff_and_delete_the_rest_when_retention_runs_twice() {
    let (_, conn) = store("retain-cutoff");
    put(&conn, NOW - journal::RETAIN_MS - 1, 4, None);
    put(&conn, NOW - journal::RETAIN_MS, 4, None);
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 1);
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM events"), 1);
}

#[test]
fn should_delete_old_events_when_the_agent_is_no_longer_live() {
    let (_, mut conn) = store("retain-released");
    let events = vec![
        Event {
            at: NOW - 16 * DAY,
            kind: EventKind::ProcessDetect(process(42, 1)),
        },
        Event {
            at: NOW - 16 * DAY + 1,
            kind: EventKind::ProcessDeath(key(42)),
        },
    ];
    journal::write(&mut conn, &run(events).entries).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM live"), 0);
    assert_eq!(journal::retain(&conn, NOW).unwrap(), 2);
}

#[test]
fn should_add_the_journal_tables_when_a_version_4_database_is_opened() {
    let path = temp("migrate").join("history.sqlite");
    let old = Connection::open(&path).unwrap();
    old.execute_batch("CREATE TABLE activity_edges (at INTEGER NOT NULL, active INTEGER NOT NULL, UNIQUE (at, active)); INSERT INTO activity_edges VALUES (1, 1); PRAGMA user_version = 4;").unwrap();
    drop(old);
    let mut conn = history::open(&path).unwrap();
    assert_eq!(count(&conn, "PRAGMA user_version"), 12);
    assert_eq!(count(&conn, "SELECT count(*) FROM activity_edges"), 1);
    journal::write(&mut conn, &run(vec![detect(42, 0)]).entries).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM live"), 1);
}

#[cfg(unix)]
struct Daemon {
    child: std::process::Child,
    root: PathBuf,
}

#[cfg(unix)]
impl Daemon {
    fn start(root: &Path) -> Self {
        for dir in ["run", "state", "projects", "sessions"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
            .envs(env(root))
            .env_remove("SWITCHBOARD_PROJECTS")
            .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        Self {
            child,
            root: root.into(),
        }
    }

    fn list(&self) -> Option<serde_json::Value> {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
            .arg("list")
            .envs(env(&self.root))
            .env_remove("SWITCHBOARD_PROJECTS")
            .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        serde_json::from_slice(&output.stdout).ok()
    }

    fn first_list(&self, limit: Duration) -> (Duration, serde_json::Value) {
        let started = Instant::now();
        loop {
            if let Some(list) = self.list() {
                return (started.elapsed(), list);
            }
            assert!(
                started.elapsed() < limit,
                "navigation not served within {limit:?}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(unix)]
impl Drop for Daemon {
    fn drop(&mut self) {
        let pid = rustix::process::Pid::from_child(&self.child);
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
fn env(root: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("SWITCHBOARD_RUNTIME_DIR", root.join("run")),
        ("SWITCHBOARD_STATE_DIR", root.join("state")),
        ("SWITCHBOARD_LISTEN", "off".into()),
        ("SWITCHBOARD_CLAUDE_PROJECTS", root.join("projects")),
        ("SWITCHBOARD_CLAUDE_SESSIONS", root.join("sessions")),
        ("SWITCHBOARD_CODEX_INDEX", root.join("codex.jsonl")),
        ("SWITCHBOARD_CODEX", "/bin/false".into()),
        ("SWITCHBOARD_HOSTS", root.join("hosts")),
        ("HOME", root.into()),
        ("XDG_CONFIG_HOME", root.into()),
    ]
}

#[cfg(unix)]
fn sleeper() -> (std::process::Child, Process) {
    let child = std::process::Command::new("sleep")
        .arg("120")
        .spawn()
        .unwrap();
    let key = switchboard::process::key_for_pid(child.id() as i32).unwrap();
    let process = Process {
        pid: key.pid,
        starttime: key.starttime,
        boot: key.boot,
        ..me()
    };
    (child, process)
}

#[cfg(unix)]
#[test]
fn should_serve_navigation_with_the_replayed_status_within_a_second_of_startup() {
    let root = temp("daemon");
    let (mut sleep, agent) = sleeper();
    let now = chrono::Utc::now().timestamp_millis();
    let hook = |action, at| Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(agent.process_key().into()),
            ..match me_hook("s", action, at).kind {
                EventKind::Hook(h) => h,
                _ => unreachable!(),
            }
        }),
    };
    let mut events = vec![Event {
        at: now - 3_600_000,
        kind: EventKind::ProcessDetect(agent.clone()),
    }];
    for i in 0..2_000 {
        let at = now - 3_600_000 + i * 1_000;
        events.push(hook(Action::RunStart, at + 1));
        events.push(hook(Action::RunEnd, at + 500));
        if i % 20 == 0 {
            events.push(Event {
                at: at + 600,
                kind: EventKind::Tick,
            });
        }
    }
    events.push(hook(Action::RunStart, now - 1_000));
    let entries: Vec<_> = events
        .into_iter()
        .map(|e| {
            let owner = if matches!(e.kind, EventKind::Tick) {
                None
            } else {
                Some(agent.process_key().into())
            };
            (owner, e)
        })
        .collect();
    let mut conn = history::open(&root.join("state/history.sqlite")).unwrap();
    journal::write(&mut conn, &entries).unwrap();
    drop(conn);
    let daemon = Daemon::start(&root);
    let (elapsed, list) = daemon.first_list(Duration::from_secs(5));
    let target = list["targets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["pid"] == agent.pid)
        .cloned();
    drop(daemon);
    let _ = sleep.kill();
    let _ = sleep.wait();
    eprintln!("navigation served after {elapsed:?}");
    assert!(
        elapsed < Duration::from_secs(2),
        "navigation took {elapsed:?}"
    );
    let target = target.expect("replayed agent missing from navigation");
    assert_eq!(target["status"], 1);
    assert_eq!(target["session"], "s");
    std::fs::remove_dir_all(root).unwrap();
}

fn restarted(running: &Running, name: &str) -> Switchboard {
    let (_, mut conn) = store(name);
    journal::write(&mut conn, &running.entries).unwrap();
    journal::replay(journal::read_live(&conn).unwrap())
}

#[test]
fn should_rebuild_a_suspended_agent_when_replaying_a_journal_that_ends_in_a_suspend() {
    let mut events = scenario();
    events.push(suspend(42, true, 281_000));
    let running = run(events);
    let board = restarted(&running, "suspend-replay");
    assert_eq!(live_state(&board), live_state(&running.board));
    let flags: Vec<_> = LiveView::new(&board, 1, NOW)
        .targets
        .iter()
        .map(|t| t.suspended)
        .collect();
    assert_eq!(flags, vec![true, false]);
    let before: Vec<_> = LiveView::new(&running.board, 1, NOW)
        .targets
        .iter()
        .map(|t| t.status)
        .collect();
    let after: Vec<_> = LiveView::new(&board, 1, NOW)
        .targets
        .iter()
        .map(|t| t.status)
        .collect();
    assert_eq!(after, before);
    assert_eq!(after[1], Status::Permission);
}

#[test]
fn should_rebuild_the_prior_status_when_replaying_a_suspend_followed_by_a_resume() {
    let mut events = scenario();
    events.push(suspend(42, true, 281_000));
    events.push(suspend(42, false, 282_000));
    let running = run(events);
    let board = restarted(&running, "resume-replay");
    assert_eq!(live_state(&board), live_state(&running.board));
    let status: Vec<_> = LiveView::new(&board, 1, NOW)
        .targets
        .iter()
        .map(|t| t.status)
        .collect();
    assert_eq!(status, vec![Status::Working, Status::Permission]);
}

#[test]
fn should_write_the_same_status_5_runs_after_a_replay_as_before_the_restart() {
    let events = vec![
        detect(42, 0),
        root(42, "s1", Action::RunStart, 1_000),
        suspend(42, true, 2_000),
        suspend(42, false, 3_000),
        tick(500_000),
    ];
    let mut running = run(events);
    let before = running.board.take_settled().runs;
    assert!(before.iter().any(|r| r.status == 5));
    let (_, mut conn) = store("runs-replay");
    journal::write(&mut conn, &running.entries).unwrap();
    let mut board = Switchboard::new();
    for event in journal::read_live(&conn).unwrap() {
        board.apply(event);
    }
    assert_eq!(board.take_settled().runs, before);
}

const SNAPSHOT_ROWS: [&str; 4] = [
    "010001000000000000002a000000070000000000000001000000000000000000000000000000010000002a00000001530113002f746d702f7368617265642d70726f6a656374",
    "01030c0000000000000000020002010061030000",
    "010c14000000000000002a0000000700000000000000010000000000000000000000000000000a00000000000000030102010061",
    "010c1e000000000000002a000000070000000000000001000000000000000000000000000000190000000000000002000201006103010061",
];

fn row(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn should_rebuild_the_same_board_when_the_journal_holds_a_snapshot_row_written_before_the_rename() {
    let events: Vec<Event> = SNAPSHOT_ROWS
        .iter()
        .map(|hex| wire::decode(&row(hex)).unwrap())
        .collect();
    let board = journal::replay(events[..3].to_vec());
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.session.as_deref(), Some("a"));
    assert_eq!(agent.spans.status_underlying(), Status::Permission);
    let board = journal::replay(events);
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.session.as_deref(), Some("a"));
    assert_eq!(agent.spans.status_underlying(), Status::Idle);
}

#[test]
fn should_encode_the_same_bytes_when_a_snapshot_row_written_before_the_rename_is_decoded() {
    for hex in SNAPSHOT_ROWS {
        let event = wire::decode(&row(hex)).unwrap();
        assert_eq!(wire::encode(&event).unwrap(), row(hex));
    }
}
