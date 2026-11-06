use switchboard::{
    Harness, Process, Switchboard,
    events::{Action, Event, EventKind, Hook, Usage},
    history::{self, Record},
    log::Log,
    process::ProcessKey,
    view::{History, Window},
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-usage-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn process() -> Process {
    Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: procfs::process::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    }
}

fn report(session: &str, message: &str, at: i64, output: u64) -> Usage {
    Usage {
        at,
        key: ProcessKey {
            pid: 42,
            starttime: 1,
            boot: 1,
        },
        session: session.into(),
        message: message.into(),
        model: "test".into(),
        tokens: [10, output, 0, 0],
        cost_micros: None,
    }
}

fn usage_event(at: i64, usage: Usage) -> Event {
    Event {
        at,
        kind: EventKind::Usage(usage),
    }
}

fn store(name: &str) -> (PathBuf, rusqlite::Connection) {
    let path = temp(name).join("history.sqlite");
    let conn = history::open(&path).unwrap();
    (path, conn)
}

#[test]
fn should_keep_the_latest_revision_of_a_message_s_usage_when_it_is_reported_several_times() {
    let (_, mut conn) = store("revision");
    let mut first = report("s", "m", 10, 2);
    history::write_usage(&mut conn, &[(20, first.clone())]).unwrap();
    history::write_usage(&mut conn, &[(21, first.clone())]).unwrap();
    first.key.pid = 43;
    first.tokens[1] = 5;
    history::write_usage(&mut conn, &[(22, first.clone())]).unwrap();
    first.tokens[1] = 3;
    history::write_usage(&mut conn, &[(19, first)]).unwrap();
    let rows = history::read_usage(&conn, 0, 1000).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].tokens, [10, 5, 0, 0]);
    assert_eq!(rows[0].key.pid, 43);
}

#[test]
fn should_keep_the_latest_revision_when_the_writer_receives_reports_out_of_order() {
    let (path, _conn) = store("writer-order");
    let (sender, writer) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    let send = |at, usage| sender.send(Record::Usage { at, usage }).unwrap();
    send(22, report("s", "m", 10, 5));
    send(19, report("s", "m", 10, 3));
    send(20, report("s", "other", 10, 1));
    drop(sender);
    writer.join().unwrap();
    let rows = history::read_usage_file(&path, 0, 1000);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().find(|u| u.message == "m").unwrap().tokens[1], 5);
}

#[test]
fn should_keep_cost_and_large_counts_when_usage_round_trips_through_sqlite() {
    let (_, mut conn) = store("roundtrip");
    let mut full = report("s", "m", 10, 2);
    full.key.boot = u128::MAX;
    full.key.starttime = u64::from(u32::MAX) * 4;
    full.cost_micros = Some(1_234_567);
    history::write_usage(&mut conn, &[(10, full.clone())]).unwrap();
    assert_eq!(history::read_usage(&conn, 0, 1000).unwrap(), vec![full]);
}

#[test]
fn should_migrate_an_older_database_when_the_usage_table_is_missing() {
    let path = temp("migrate").join("history.sqlite");
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
            start INTEGER NOT NULL, end INTEGER NOT NULL, PRIMARY KEY (session, id));
        PRAGMA user_version = 2;",
    )
    .unwrap();
    drop(old);
    let conn = history::open(&path).unwrap();
    assert!(history::read_usage(&conn, 0, 1000).unwrap().is_empty());
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 3);
}

#[tokio::test]
async fn should_not_grow_the_log_or_the_board_when_usage_events_arrive() {
    let dir = temp("ingest");
    let (log, board) = Log::recover(&dir).unwrap();
    let (events, inbox) = tokio::sync::mpsc::channel(8);
    let (views, _live) = tokio::sync::watch::channel(Default::default());
    let (queries, query_inbox) = tokio::sync::mpsc::channel(1);
    let (history, written) = std::sync::mpsc::channel();
    let task = tokio::spawn(switchboard::ingest::run(
        log,
        board,
        inbox,
        views,
        query_inbox,
        Default::default(),
        history,
    ));
    for i in 0..3 {
        events
            .send(usage_event(100 + i, report("s", &format!("m{i}"), 100, 1)))
            .await
            .unwrap();
    }
    let (reply, answer) = tokio::sync::oneshot::channel();
    let window = Window::utc(0, 1000).unwrap();
    queries.send(switchboard::ingest::Query { window, reply }).await.unwrap();
    assert!(answer.await.unwrap().usage.is_empty());
    drop(events);
    task.await.unwrap().unwrap();
    let logged: u64 = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().metadata().unwrap().len())
        .sum();
    assert_eq!(logged, 0);
    let records: Vec<_> = written.try_iter().collect();
    assert_eq!(records.len(), 3);
    assert!(records.iter().all(|r| matches!(r, Record::Usage { .. })));
}

#[test]
fn should_hold_no_usage_in_the_board_and_leave_the_agent_unchanged_when_usage_is_applied() {
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process()),
    });
    assert!(!board.apply(usage_event(5, report("s", "m", 5, 1))));
    assert_eq!(board.agents().next().unwrap().spans.status(), 0);
}

fn lane_board(session: &str, at: i64) -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event {
        at,
        kind: EventKind::ProcessDetect(process()),
    });
    board.apply(Event {
        at: at + 1,
        kind: EventKind::Hook(Hook {
            key: Some(process().process_key()),
            session: session.into(),
            writer: "".into(),
            correlation: None,
            action: Action::RunStart,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
        }),
    });
    board
}

fn draw(board: &Switchboard, window: &Window, path: &Path) -> serde_json::Value {
    let history = History {
        version: 1,
        generated_at: window.start + 10_000,
        agents: board.agents().cloned().collect(),
        usage: history::read_usage_file(path, window.start, window.end),
        activity: Vec::new(),
    };
    switchboard::view::envelope(history, window)
}

#[test]
fn should_return_a_window_s_usage_from_sqlite_in_the_timeline() {
    let window = Window::utc(1_000_000, 2_000_000).unwrap();
    let (path, mut conn) = store("timeline");
    history::write_usage(
        &mut conn,
        &[
            (1, report("s", "in", 1_500_000, 7)),
            (1, report("s", "before", 999_999, 100)),
            (1, report("s", "after", 2_000_000, 100)),
        ],
    )
    .unwrap();
    let data = draw(&lane_board("s", window.start), &window, &path);
    assert_eq!(data["totals"]["tok_in"], 10);
    assert_eq!(data["totals"]["tok_out"], 7);
    let models = &data["detail"]["sessions"]["s"]["usage"];
    assert_eq!(models.as_array().unwrap().len(), 1);
    assert_eq!(models[0]["tokens"]["output"], 7);
}

#[test]
fn should_report_no_usage_when_the_history_database_does_not_exist() {
    let window = Window::utc(1_000_000, 2_000_000).unwrap();
    let path = temp("absent").join("history.sqlite");
    let data = draw(&lane_board("s", window.start), &window, &path);
    assert_eq!(data["totals"]["tok_in"], 0);
    assert!(data["totals"]["cost_usd"].is_null());
}

fn frame(bytes: &[u8]) -> Vec<u8> {
    let mut out = (bytes.len() as u32).to_le_bytes().to_vec();
    out.extend(bytes);
    out
}

#[test]
fn should_skip_usage_frames_in_an_old_log_without_decoding_them() {
    let dir = temp("old-log");
    let (mut log, _) = Log::recover(&dir).unwrap();
    let detect = Event {
        at: 1,
        kind: EventKind::ProcessDetect(process()),
    };
    log.append(std::slice::from_ref(&detect)).unwrap();
    drop(log);
    let path = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    let valid = switchboard::wire::encode(&usage_event(2, report("s", "m", 2, 1))).unwrap();
    let mut undecodable = vec![1, 6];
    undecodable.extend(2i64.to_le_bytes());
    undecodable.extend([0xff; 3]);
    let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(&frame(&valid)).unwrap();
    file.write_all(&frame(&undecodable)).unwrap();
    drop(file);
    let (_, board) = Log::recover(&dir).unwrap();
    assert_eq!(board.agents().count(), 1);
}

#[test]
fn should_not_drop_the_writer_s_records_when_usage_and_children_arrive_together() {
    let (path, _conn) = store("mixed");
    let (sender, writer) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    sender
        .send(Record::Closed(vec![switchboard::children::Closed {
            session: "s".into(),
            id: "c".into(),
            label: "a".into(),
            start: 1,
            end: 2,
        }]))
        .unwrap();
    sender
        .send(Record::Usage {
            at: 3,
            usage: report("s", "m", 3, 1),
        })
        .unwrap();
    drop(sender);
    writer.join().unwrap();
    let conn = history::open(&path).unwrap();
    assert_eq!(history::read(&conn, 0, 100).unwrap().len(), 1);
    assert_eq!(history::read_usage(&conn, 0, 100).unwrap().len(), 1);
}
