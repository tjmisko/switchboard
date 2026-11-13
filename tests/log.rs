#![cfg(feature = "history")]
mod common;

use switchboard::{
    Harness, Process,
    model::events::{Action, ChildObservation, Event, EventKind, Hook, Usage},
    history, journal, log, wire,
};
use rusqlite::Connection;
use std::path::{Path, PathBuf};

const NOW: i64 = 1_800_000_000_000;
const T: i64 = NOW - 60 * 60 * 1000;

fn dir(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-log-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn process(pid: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    }
}

fn hook(pid: i32, session: &str, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(process(pid).process_key().into()),
            session: session.into(),
            writer: "".into(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
        }),
    }
}

fn frame(event: &Event) -> Vec<u8> {
    let bytes = wire::encode(event).unwrap();
    let mut out = (bytes.len() as u32).to_le_bytes().to_vec();
    out.extend(bytes);
    out
}

fn segment(dir: &Path, day: &str, events: &[Event]) -> PathBuf {
    let path = dir.join(format!("{day}.sblog"));
    std::fs::write(&path, events.iter().flat_map(frame).collect::<Vec<_>>()).unwrap();
    path
}

fn scenario(at: i64) -> Vec<Event> {
    agents(at, 42, 43)
}

fn agents(at: i64, a: i32, b: i32) -> Vec<Event> {
    let child = ChildObservation {
        key: process(a).process_key().into(),
        session: "s".into(),
        id: "kid".into(),
        label: "worker".into(),
        start: at + 2_000,
        last_activity: at + 3_000,
        end: Some(at + 4_000),
    };
    vec![
        Event { at, kind: EventKind::ProcessDetect(process(a)) },
        hook(a, "s", Action::RunStart, at + 1_000),
        Event { at: at + 1_500, kind: EventKind::Activity { active: true } },
        Event { at: at + 2_000, kind: EventKind::ChildObserved(child) },
        hook(a, "s", Action::RunEnd, at + 5_000),
        Event { at: at + 6_000, kind: EventKind::ProcessDeath(process(a).process_key()) },
        Event { at: at + 7_000, kind: EventKind::ProcessDetect(process(b)) },
        hook(b, "t", Action::RunStart, at + 8_000),
        Event { at: at + 300_000, kind: EventKind::Tick },
    ]
}

fn store(dir: &Path) -> Connection {
    history::open(&dir.join("history.sqlite")).unwrap()
}

fn import(conn: &mut Connection, dir: &Path) -> log::Imported {
    log::import(conn, dir, NOW, &mut |_| true).unwrap()
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| row.get(0))
        .unwrap()
}

fn tables(conn: &Connection) -> Vec<i64> {
    ["events", "agents", "runs", "children", "activity_edges", "live", "usage"]
        .iter()
        .map(|table| count(conn, table))
        .collect()
}

#[test]
fn should_import_an_old_log_once_and_archive_it_when_the_daemon_first_starts() {
    let dir = dir("once");
    let logs = dir.join("log");
    std::fs::create_dir_all(&logs).unwrap();
    segment(&logs, "2026-11-01", &scenario(T));
    let mut conn = store(&dir);
    let done = import(&mut conn, &logs);
    assert!(done.finished);
    assert_eq!(done.frames, 9);
    assert!(log::segments(&logs).unwrap().is_empty());
    assert!(logs.join("archive/2026-11-01.sblog").exists());
    let stored = history::read_stored(&conn, T, NOW).unwrap();
    assert_eq!(stored.agents.len(), 2);
    assert!(stored.agents.iter().any(|a| a.key.process().is_some_and(|k| k.pid == 42) && a.ended_at == Some(T + 6_000)));
    assert!(stored.runs.iter().any(|r| r.key.process().is_some_and(|k| k.pid == 42) && r.session == "s" && r.status == 1));
    assert!(stored.runs.iter().any(|r| r.key.process().is_some_and(|k| k.pid == 43) && r.session == "t"));
    assert_eq!(stored.children.len(), 1);
    assert_eq!(stored.activity, vec![(T + 1_500, true)]);
    let before = tables(&conn);
    assert!(import(&mut conn, &logs).finished);
    assert_eq!(tables(&conn), before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_write_imported_events_below_the_journal_and_never_replay_them() {
    let dir = dir("below");
    let logs = dir.join("log");
    std::fs::create_dir_all(&logs).unwrap();
    segment(&logs, "2026-11-01", &scenario(T));
    let mut conn = store(&dir);
    import(&mut conn, &logs);
    assert_eq!(count(&conn, "events"), 8);
    assert_eq!(count(&conn, "live"), 0);
    let top: i64 = conn.query_row("SELECT max(seq) FROM events", [], |row| row.get(0)).unwrap();
    assert!(top < 0);
    assert!(journal::read_live(&conn).unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_resume_an_interrupted_import_without_duplicating_rows() {
    let clean = dir("clean");
    let broken = dir("broken");
    let mut events = Vec::new();
    for i in 0..2_500 {
        let (a, b) = (100 + i as i32 * 2, 101 + i as i32 * 2);
        events.extend(agents(T + i * 1_000, a, b).into_iter().filter(|e| !matches!(e.kind, EventKind::Tick)));
        events.push(Event {
            at: T + i * 1_000 + 400_000,
            kind: EventKind::ProcessDeath(process(b).process_key()),
        });
    }
    for root in [&clean, &broken] {
        let logs = root.join("log");
        std::fs::create_dir_all(&logs).unwrap();
        segment(&logs, "2026-11-01", &events[..events.len() / 2]);
        segment(&logs, "2026-11-02", &events[events.len() / 2..]);
    }
    let mut whole = store(&clean);
    assert!(import(&mut whole, &clean.join("log")).finished);
    let mut conn = store(&broken);
    let mut chunks = 0;
    let stopped = log::import(&mut conn, &broken.join("log"), NOW, &mut |_| {
        chunks += 1;
        false
    })
    .unwrap();
    assert!(!stopped.finished);
    assert_eq!(chunks, 1);
    assert_eq!(log::segments(&broken.join("log")).unwrap().len(), 2);
    assert!(count(&conn, "events") > 0);
    assert!(import(&mut conn, &broken.join("log")).finished);
    assert_eq!(tables(&conn), tables(&whole));
    let rows = |conn: &Connection| {
        conn.prepare("SELECT seq, at, kind, key, bytes FROM events ORDER BY seq")
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, Option<Vec<u8>>>(3)?,
                    row.get::<_, Vec<u8>>(4)?,
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    assert_eq!(rows(&conn), rows(&whole));
    std::fs::remove_dir_all(clean).unwrap();
    std::fs::remove_dir_all(broken).unwrap();
}

#[test]
fn should_import_complete_frames_when_the_final_frame_is_incomplete() {
    let dir = dir("tail");
    let logs = dir.join("log");
    std::fs::create_dir_all(&logs).unwrap();
    let path = segment(&logs, "2026-11-01", &scenario(T)[..2]);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend([20, 0, 0, 0, 1, 4, 0]);
    std::fs::write(&path, bytes).unwrap();
    let mut conn = store(&dir);
    let done = import(&mut conn, &logs);
    assert!(done.finished);
    assert_eq!(done.frames, 2);
    assert_eq!(count(&conn, "agents"), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_stop_reading_a_segment_and_keep_the_rest_when_a_length_is_corrupt() {
    let dir = dir("corrupt");
    let logs = dir.join("log");
    std::fs::create_dir_all(&logs).unwrap();
    let path = segment(&logs, "2026-11-01", &scenario(T)[..2]);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend([255, 255, 255, 255, 1, 4]);
    bytes.extend(frame(&hook(42, "s", Action::RunEnd, T + 5_000)));
    std::fs::write(&path, bytes).unwrap();
    segment(&logs, "2026-11-02", &scenario(T + 10_000)[6..8]);
    let mut conn = store(&dir);
    let done = import(&mut conn, &logs);
    assert!(done.finished);
    assert_eq!(done.frames, 4);
    assert_eq!(count(&conn, "agents"), 2);
    assert!(log::segments(&logs).unwrap().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_skip_usage_frames_in_an_old_log_without_decoding_them() {
    let dir = dir("usage");
    let logs = dir.join("log");
    std::fs::create_dir_all(&logs).unwrap();
    let path = segment(&logs, "2026-11-01", &scenario(T)[..1]);
    let usage = Event {
        at: T + 1,
        kind: EventKind::Usage(Usage {
            at: T + 1,
            key: process(42).process_key().into(),
            session: "s".into(),
            message: "m".into(),
            model: "x".into(),
            tokens: [1, 2, 3, 4],
            cost_micros: None,
        }),
    };
    let mut undecodable = vec![1, wire::USAGE_KIND];
    undecodable.extend((T + 2).to_le_bytes());
    undecodable.extend([0xff; 3]);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes.extend(frame(&usage));
    bytes.extend((undecodable.len() as u32).to_le_bytes());
    bytes.extend(undecodable);
    std::fs::write(&path, bytes).unwrap();
    let mut conn = store(&dir);
    let done = import(&mut conn, &logs);
    assert_eq!((done.frames, done.events, done.skipped), (3, 1, 0));
    assert_eq!(count(&conn, "usage"), 0);
    assert_eq!(count(&conn, "events"), 1);
    assert_eq!(count(&conn, "agents"), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_skip_raw_events_older_than_retention_but_keep_their_history_when_importing() {
    let dir = dir("old");
    let logs = dir.join("log");
    std::fs::create_dir_all(&logs).unwrap();
    segment(&logs, "2020-01-01", &scenario(NOW - journal::RETAIN_MS - 60 * 60 * 1000));
    let mut conn = store(&dir);
    import(&mut conn, &logs);
    assert_eq!(count(&conn, "events"), 0);
    assert_eq!(count(&conn, "agents"), 2);
    assert!(count(&conn, "runs") > 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_finish_with_nothing_to_do_when_the_log_directory_is_missing() {
    let dir = dir("missing");
    let mut conn = store(&dir);
    let done = import(&mut conn, &dir.join("absent"));
    assert!(done.finished);
    assert_eq!(done.frames, 0);
    assert!(!dir.join("absent").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_end_agents_left_open_by_the_old_log_at_its_last_event_unless_still_running() {
    let dir = dir("open");
    let logs = dir.join("log");
    std::fs::create_dir_all(&logs).unwrap();
    let alive = switchboard::process::key_for_pid(std::process::id() as i32).unwrap();
    let running = Process {
        pid: alive.pid,
        starttime: alive.starttime,
        boot: alive.boot,
        ..process(0)
    };
    let child = ChildObservation {
        key: process(50).process_key().into(),
        session: "s".into(),
        id: "open".into(),
        label: "worker".into(),
        start: T + 2_000,
        last_activity: T + 290_000,
        end: None,
    };
    segment(&logs, "2026-11-01", &[
        Event { at: T, kind: EventKind::ProcessDetect(process(50)) },
        Event { at: T, kind: EventKind::ProcessDetect(running) },
        hook(50, "s", Action::RunStart, T + 1_000),
        Event { at: T + 2_000, kind: EventKind::ChildObserved(child) },
        Event { at: T + 300_000, kind: EventKind::Tick },
    ]);
    let mut conn = store(&dir);
    assert!(import(&mut conn, &logs).finished);
    let ended = |pid: i32| -> Option<i64> {
        conn.query_row("SELECT ended_at FROM agents WHERE pid = ?1", [pid], |row| row.get(0)).unwrap()
    };
    assert_eq!(ended(50), Some(T + 300_000));
    assert_eq!(ended(alive.pid), None);
    let stored = history::read_stored(&conn, T, NOW).unwrap();
    let last = stored.runs.iter().filter(|r| r.key.process().is_some_and(|k| k.pid == 50)).map(|r| r.end).max();
    assert_eq!(last, Some(T + 300_000));
    assert!(stored.children.iter().any(|c| c.id == "open" && c.end == T + 300_000));
    std::fs::remove_dir_all(dir).unwrap();
}
