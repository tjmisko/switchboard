#![cfg(feature = "history")]
mod common;

use rusqlite::Connection;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use switchboard::{
    children::Closed,
    history::{self, Message},
    model::events::ChildKind,
};

fn db_path(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-history-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("history.sqlite")
}

fn child(session: &str, id: &str, label: &str, start: i64, end: i64) -> Closed {
    Closed {
        session: session.into(),
        id: id.into(),
        label: label.into(),
        start,
        end,
        suspect: false,
        kind: switchboard::model::events::ChildKind::Plain,
    }
}

const DAY: i64 = 86_400_000;

#[test]
fn should_keep_one_row_from_the_earliest_start_to_the_latest_end_when_a_child_is_written_twice() {
    let mut conn = history::open(&db_path("twice")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 200)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 50, 300)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows, vec![child("s", "c", "a", 50, 300)]);
}

#[test]
fn should_keep_the_later_end_when_records_arrive_out_of_order() {
    let mut conn = history::open(&db_path("order")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 500)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 300)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows[0].end, 500);
}

#[test]
fn should_not_shorten_a_child_when_an_older_record_arrives_after_a_longer_one() {
    let mut conn = history::open(&db_path("shorten")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 500)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 200, 400)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!((rows[0].start, rows[0].end), (100, 500));
}

#[test]
fn should_keep_the_last_non_empty_label_when_a_later_record_has_an_empty_one() {
    let mut conn = history::open(&db_path("label")).unwrap();
    history::write(&mut conn, &[child("s", "c", "first", 100, 200)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "second", 100, 200)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "", 100, 300)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows[0].label, "second");
    assert_eq!(rows[0].end, 300);
}

#[test]
fn should_keep_children_separate_when_two_sessions_use_the_same_child_id() {
    let mut conn = history::open(&db_path("sessions")).unwrap();
    history::write(
        &mut conn,
        &[
            child("one", "c", "a", 100, 200),
            child("two", "c", "b", 150, 250),
        ],
    )
    .unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].session, "one");
    assert_eq!(rows[1].session, "two");
}

#[test]
fn should_return_a_child_that_started_days_before_the_window_but_overlaps_it() {
    let mut conn = history::open(&db_path("overlap")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 0, 3 * DAY + 10)]).unwrap();
    let rows = history::read(&conn, 3 * DAY, 4 * DAY).unwrap();
    assert_eq!(rows.len(), 1);
}

#[test]
fn should_leave_out_a_child_that_ends_exactly_when_the_window_starts() {
    let mut conn = history::open(&db_path("edge")).unwrap();
    history::write(
        &mut conn,
        &[
            child("s", "before", "a", 0, 1000),
            child("s", "after", "a", 2000, 3000),
        ],
    )
    .unwrap();
    assert!(history::read(&conn, 1000, 2000).unwrap().is_empty());
}

#[test]
fn should_return_no_children_and_no_error_for_a_new_database() {
    let conn = history::open(&db_path("new")).unwrap();
    assert_eq!(history::read(&conn, 0, DAY).unwrap(), vec![]);
}

#[test]
fn should_keep_existing_rows_when_reopening_an_existing_database() {
    let path = db_path("reopen");
    let mut conn = history::open(&path).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 200)]).unwrap();
    drop(conn);
    let conn = history::open(&path).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);
    assert_eq!(history::read(&conn, 0, 1000).unwrap().len(), 1);
}

const RETRY: Duration = Duration::from_millis(10);

fn wait_for_rows(path: &Path, count: usize) -> Vec<Closed> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let rows = history::open(path)
            .and_then(|conn| history::read(&conn, 0, i64::MAX))
            .unwrap_or_default();
        if rows.len() >= count || Instant::now() > deadline {
            return rows;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn should_accept_records_without_waiting_when_the_writer_is_stalled() {
    let path = db_path("stalled");
    let mut lock = history::open(&path).unwrap();
    let held = lock
        .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
        .unwrap();
    let (sender, _writer) = history::spawn(path.clone(), RETRY).unwrap();
    sender
        .send(Message::Closed(vec![child("s", "first", "a", 0, 10)]))
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    for i in 0..1000 {
        sender
            .send(Message::Closed(vec![child(
                "s",
                &i.to_string(),
                "a",
                i,
                i + 10,
            )]))
            .unwrap();
    }
    assert!(started.elapsed() < Duration::from_secs(1));
    held.commit().unwrap();
    drop(lock);
    assert_eq!(wait_for_rows(&path, 1001).len(), 1001);
}

#[test]
fn should_retry_a_failed_batch_and_write_it_when_the_database_can_be_written_again() {
    let dir = db_path("retry").parent().unwrap().to_path_buf();
    let blocker = dir.join("blocked");
    std::fs::write(&blocker, "").unwrap();
    let path = blocker.join("history.sqlite");
    let (sender, _writer) = history::spawn(path.clone(), RETRY).unwrap();
    sender
        .send(Message::Closed(vec![child("s", "c", "first", 100, 200)]))
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    sender
        .send(Message::Closed(vec![child("s", "c", "", 50, 300)]))
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));
    std::fs::remove_file(&blocker).unwrap();
    assert_eq!(
        wait_for_rows(&path, 1),
        vec![child("s", "c", "first", 50, 300)]
    );
}

#[test]
fn should_write_what_is_queued_and_exit_when_the_channel_closes() {
    let path = db_path("close");
    let (sender, writer) = history::spawn(path.clone(), RETRY).unwrap();
    sender
        .send(Message::Closed(vec![child("s", "c", "a", 100, 200)]))
        .unwrap();
    drop(sender);
    writer.join().unwrap();
    let conn = history::open(&path).unwrap();
    assert_eq!(history::read(&conn, 0, 1000).unwrap().len(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn should_run_the_writer_at_nice_19_when_on_linux() {
    let (_sender, _writer) = history::spawn(db_path("nice"), RETRY).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let nices: Vec<i64> = std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(Result::ok)
            .filter(|task| {
                std::fs::read_to_string(task.path().join("comm"))
                    .is_ok_and(|comm| comm.trim() == "sb-history")
            })
            .filter_map(|task| {
                let stat = std::fs::read_to_string(task.path().join("stat")).ok()?;
                let fields: Vec<_> = stat.rsplit_once(')')?.1.split_whitespace().collect();
                fields.get(16)?.parse().ok()
            })
            .collect();
        if !nices.is_empty() && nices.iter().all(|nice| *nice == 19) {
            return;
        }
        assert!(Instant::now() < deadline, "writer nice values: {nices:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn window(query: &str) -> switchboard::view::Window {
    switchboard::view::Window::from_query(query).unwrap()
}

#[test]
fn should_return_the_same_children_for_the_same_utc_window_whatever_the_daemons_tz_is() {
    let path = db_path("tz-same");
    let mut conn = history::open(&path).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 1_000, 5_000)]).unwrap();
    let first = window("start=0&end=10000");
    let second = window("end=10000&start=0");
    assert_eq!((first.start, first.end), (0, 10_000));
    assert_eq!((second.start, second.end), (0, 10_000));
    assert_eq!(
        history::read_file(&path, first.start, first.end),
        history::read_file(&path, second.start, second.end)
    );
    assert_eq!(history::read_file(&path, first.start, first.end).len(), 1);
}

#[test]
fn should_include_children_in_the_repeated_hour_of_a_25_hour_daylight_saving_day() {
    let hour = 3_600_000;
    let start = 1_793_505_600_000; // 2026-11-01T04:00:00Z, New York midnight
    let end = start + 25 * hour;
    let path = db_path("tz-dst");
    let mut conn = history::open(&path).unwrap();
    history::write(
        &mut conn,
        &[
            child(
                "s",
                "repeat",
                "a",
                start + 2 * hour + 1_800_000,
                start + 2 * hour + 2_400_000,
            ),
            child(
                "s",
                "late",
                "a",
                start + 24 * hour + 1_800_000,
                start + 25 * hour - 1,
            ),
            child("s", "next", "a", end, end + hour),
        ],
    )
    .unwrap();
    let found = window(&format!("start={start}&end={end}"));
    let ids: Vec<_> = history::read_file(&path, found.start, found.end)
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids, vec!["repeat", "late"]);
}

#[test]
fn should_reject_a_window_that_is_empty_reversed_or_too_long() {
    for query in [
        "start=5&end=5",
        "start=9&end=5",
        "start=0&end=999999999999",
        "start=-9223372036854775808&end=1",
        "start=x&end=5",
        "start=5",
        "",
    ] {
        assert!(
            switchboard::view::Window::from_query(query).is_err(),
            "{query}"
        );
    }
}

#[test]
fn should_fall_back_to_the_local_day_when_only_day_is_given() {
    let found = window("day=2026-11-05");
    let local = switchboard::view::Window::local("2026-11-05").unwrap();
    assert_eq!((found.start, found.end), (local.start, local.end));
}

#[test]
fn should_record_a_tz_changes_row_when_the_local_offset_changes_and_none_when_it_does_not() {
    let conn = history::open(&db_path("tz-rows")).unwrap();
    let count = |conn: &rusqlite::Connection| -> i64 {
        conn.query_row("SELECT count(*) FROM tz_changes", [], |row| row.get(0))
            .unwrap()
    };
    assert!(history::record_zone(&conn, 1, -18_000, "America/New_York").unwrap());
    assert!(!history::record_zone(&conn, 2, -18_000, "America/New_York").unwrap());
    assert_eq!(count(&conn), 1);
    assert!(history::record_zone(&conn, 3, -14_400, "America/New_York").unwrap());
    assert!(history::record_zone(&conn, 4, -14_400, "").unwrap());
    assert!(!history::record_zone(&conn, 5, -14_400, "").unwrap());
    assert_eq!(count(&conn), 3);
}

#[test]
fn should_record_the_current_zone_once_when_the_writer_starts() {
    let path = db_path("tz-start");
    let (sender, thread) = history::spawn(path.clone(), RETRY).unwrap();
    drop(sender);
    thread.join().unwrap();
    let conn = history::open(&path).unwrap();
    let count: i64 = conn
        .query_row("SELECT count(*) FROM tz_changes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

const V5_DDL: &str = "CREATE TABLE children (
    session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
    start INTEGER NOT NULL, end INTEGER NOT NULL, PRIMARY KEY (session, id));
    INSERT INTO children VALUES ('s', 'c', 'a', 100, 200), ('s', 'd', 'b', 300, 400);
    PRAGMA user_version = 5;";

fn v5_path(name: &str) -> PathBuf {
    let path = db_path(name);
    let old = Connection::open(&path).unwrap();
    old.execute_batch(V5_DDL).unwrap();
    path
}

fn version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

fn suspect_columns(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT (SELECT count(*) FROM pragma_table_info('subagents') WHERE name = 'suspect')
            + (SELECT count(*) FROM pragma_table_info('children') WHERE name = 'suspect')",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

#[test]
fn should_add_the_suspect_column_and_keep_rows_when_a_version_5_database_is_opened() {
    let path = v5_path("migrate-v5");
    let conn = history::open(&path).unwrap();
    assert_eq!(suspect_columns(&conn), 1);
    assert_eq!(version(&conn), 12);
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| !row.suspect));
    assert_eq!(rows[0], child("s", "c", "a", 100, 200));
}

#[test]
fn should_change_nothing_when_a_migrated_database_is_opened_again() {
    let path = v5_path("migrate-twice");
    drop(history::open(&path).unwrap());
    let mut conn = history::open(&path).unwrap();
    assert_eq!(suspect_columns(&conn), 1);
    assert_eq!(version(&conn), 12);
    assert_eq!(history::read(&conn, 0, 1000).unwrap().len(), 2);
    history::write(
        &mut conn,
        &[Closed {
            suspect: true,
            ..child("s", "e", "x", 1, 2)
        }],
    )
    .unwrap();
    drop(conn);
    let conn = history::open(&path).unwrap();
    assert!(
        history::read(&conn, 0, 1000)
            .unwrap()
            .iter()
            .any(|row| row.id == "e" && row.suspect)
    );
}

#[test]
fn should_finish_the_migration_when_the_column_exists_but_the_version_is_still_5() {
    let path = v5_path("migrate-half");
    let old = Connection::open(&path).unwrap();
    old.execute_batch("ALTER TABLE children ADD COLUMN suspect INTEGER NOT NULL DEFAULT 0")
        .unwrap();
    drop(old);
    let conn = history::open(&path).unwrap();
    assert_eq!(suspect_columns(&conn), 1);
    assert_eq!(version(&conn), 12);
}

#[test]
fn should_read_children_without_changing_the_file_when_a_version_5_database_is_read_only() {
    let path = v5_path("readonly-v5");
    let rows = history::read_file(&path, 0, 1000);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| !row.suspect));
    let conn = Connection::open(&path).unwrap();
    assert_eq!(suspect_columns(&conn), 0);
    assert_eq!(version(&conn), 5);
}

fn span(start: i64, end: i64, suspect: bool) -> Closed {
    Closed {
        suspect,
        ..child("s", "c", "a", start, end)
    }
}

#[test]
fn should_keep_the_existing_label_when_the_incoming_label_is_empty_on_a_suspect_merge() {
    let mut conn = history::open(&db_path("label-suspect")).unwrap();
    history::write(&mut conn, &[span(100, 200, true)]).unwrap();
    history::write(
        &mut conn,
        &[Closed {
            label: "".into(),
            ..span(100, 200, false)
        }],
    )
    .unwrap();
    assert_eq!(history::read(&conn, 0, 1000).unwrap()[0].label, "a");
}

#[test]
fn should_read_stored_history_when_a_full_version_5_database_is_read_only() {
    let path = db_path("readonly-v5-full");
    let conn = history::open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO subagents (session, id, type, start, end) VALUES ('s', 'c', 'a', 100, 200);
        ALTER TABLE subagents DROP COLUMN suspect; PRAGMA user_version = 5;",
    )
    .unwrap();
    drop(conn);
    let stored = history::read_stored_file(&path, 0, 1000);
    assert_eq!(stored.children, vec![child("s", "c", "a", 100, 200)]);
    assert_eq!(suspect_columns(&Connection::open(&path).unwrap()), 0);
}

fn v8_path(name: &str) -> PathBuf {
    let path = db_path(name);
    let old = Connection::open(&path).unwrap();
    old.execute_batch(
        "CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
            start INTEGER NOT NULL, end INTEGER NOT NULL, suspect INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (session, id));
        INSERT INTO children VALUES ('s', 'kid', 'implementer', 100, 20000, 0);
        INSERT INTO children VALUES ('s', 'wf_1', 'workflow', 100, 20000, 0);
        INSERT INTO children VALUES ('gone', 'old', 'reviewer', 100, 20000, 0);
        PRAGMA user_version = 8;",
    )
    .unwrap();
    path
}

fn legacy(conn: &Connection, id: &str) -> Vec<bool> {
    conn.prepare("SELECT legacy FROM subagents WHERE id = ?1 ORDER BY start")
        .unwrap()
        .query_map([id], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn should_mark_merged_subagent_rows_as_legacy_when_a_version_8_database_is_opened() {
    let conn = history::open(&v8_path("migrate-v8")).unwrap();
    assert_eq!(version(&conn), 12);
    assert_eq!(history::read(&conn, 0, 100_000).unwrap().len(), 3);
    assert_eq!(legacy(&conn, "kid"), [true]);
    assert_eq!(legacy(&conn, "wf_1"), [false]);
}

fn kinds(rows: &[Closed]) -> Vec<(&str, ChildKind)> {
    rows.iter().map(|row| (row.id.as_str(), row.kind)).collect()
}

fn v11_path(name: &str) -> PathBuf {
    let path = db_path(name);
    drop(history::open(&path).unwrap());
    let old = Connection::open(&path).unwrap();
    old.execute_batch(
        "ALTER TABLE subagents DROP COLUMN kind;
        INSERT INTO subagents (session, id, type, start, end) VALUES
            ('s', 'kid', 'implementer', 100, 200),
            ('s', 'wf_9', 'workflow', 150, 300);
        PRAGMA user_version = 11;",
    )
    .unwrap();
    path
}

#[test]
fn should_mark_workflow_rows_by_kind_when_a_version_8_database_is_opened() {
    let conn = history::open(&v8_path("kind-v8")).unwrap();
    let rows = history::read(&conn, 0, 100_000).unwrap();
    assert_eq!(
        kinds(&rows),
        [
            ("old", ChildKind::Plain),
            ("kid", ChildKind::Plain),
            ("wf_1", ChildKind::Workflow)
        ]
    );
}

#[test]
fn should_add_the_kind_column_and_mark_workflow_rows_when_a_version_11_database_is_opened() {
    let conn = history::open(&v11_path("kind-v11")).unwrap();
    assert_eq!(version(&conn), 12);
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(
        kinds(&rows),
        [("kid", ChildKind::Plain), ("wf_9", ChildKind::Workflow)]
    );
}

#[test]
fn should_split_workflow_rows_from_children_when_a_migrated_version_11_database_is_read() {
    let path = v11_path("kind-v11-stored");
    drop(history::open(&path).unwrap());
    let stored = history::read_stored_file(&path, 0, 1000);
    assert_eq!(kinds(&stored.children), [("kid", ChildKind::Plain)]);
    assert_eq!(stored.workflows.len(), 1);
    assert_eq!(stored.workflows[0].id, "wf_9");
    assert_eq!(stored.workflows[0].status, "unknown");
}

#[test]
fn should_mark_workflow_rows_only_once_when_a_migrated_database_is_opened_again() {
    let path = v11_path("kind-once");
    let mut conn = history::open(&path).unwrap();
    history::write(&mut conn, &[child("s", "wf_late", "plain", 400, 500)]).unwrap();
    drop(conn);
    let conn = history::open(&path).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(
        kinds(&rows),
        [
            ("kid", ChildKind::Plain),
            ("wf_9", ChildKind::Workflow),
            ("wf_late", ChildKind::Plain)
        ]
    );
}

#[test]
fn should_derive_the_kind_without_changing_the_file_when_a_version_11_database_is_read_only() {
    let path = v11_path("kind-readonly");
    let rows = history::read_file(&path, 0, 1000);
    assert_eq!(
        kinds(&rows),
        [("kid", ChildKind::Plain), ("wf_9", ChildKind::Workflow)]
    );
    let conn = Connection::open(&path).unwrap();
    assert_eq!(version(&conn), 11);
}

#[test]
fn should_round_trip_the_kind_when_a_workflow_row_is_written_and_read() {
    let mut conn = history::open(&db_path("kind-round-trip")).unwrap();
    let run = Closed {
        kind: ChildKind::Workflow,
        ..child("s", "run", "build", 100, 200)
    };
    history::write(&mut conn, &[run.clone(), child("s", "kid", "a", 100, 200)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows, vec![child("s", "kid", "a", 100, 200), run]);
}

#[test]
fn should_read_an_unknown_kind_as_plain_when_a_row_holds_one() {
    let conn = history::open(&db_path("kind-unknown")).unwrap();
    conn.execute_batch(
        "INSERT INTO subagents (session, id, type, start, end, kind) VALUES ('s', 'c', 'a', 100, 200, 'later');",
    )
    .unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(kinds(&rows), [("c", ChildKind::Plain)]);
}

#[test]
fn should_replace_a_legacy_row_with_bursts_when_rebuilt_bursts_overlap_it() {
    let mut conn = history::open(&v8_path("legacy-replace")).unwrap();
    history::write(
        &mut conn,
        &[
            child("s", "kid", "", 100, 600),
            child("s", "kid", "", 15000, 20000),
        ],
    )
    .unwrap();
    let rows: Vec<_> = history::read(&conn, 0, 100_000)
        .unwrap()
        .into_iter()
        .filter(|row| row.id == "kid")
        .map(|row| (row.start, row.end, row.label))
        .collect();
    assert_eq!(
        rows,
        [
            (100, 600, "implementer".to_string()),
            (15000, 20000, "implementer".to_string())
        ]
    );
    assert_eq!(legacy(&conn, "kid"), [false, false]);
}

#[test]
fn should_keep_a_legacy_row_when_no_burst_is_written_for_it() {
    let mut conn = history::open(&v8_path("legacy-keep")).unwrap();
    history::write(&mut conn, &[child("s", "kid", "x", 100, 600)]).unwrap();
    let old: Vec<_> = history::read(&conn, 0, 100_000)
        .unwrap()
        .into_iter()
        .filter(|row| row.id == "old")
        .collect();
    assert_eq!(old, [child("gone", "old", "reviewer", 100, 20000)]);
    assert_eq!(legacy(&conn, "old"), [true]);
}

#[test]
fn should_keep_bursts_apart_when_they_do_not_overlap() {
    let mut conn = history::open(&db_path("apart")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 200)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 500, 900)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 150, 250)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(
        rows,
        vec![
            child("s", "c", "a", 100, 250),
            child("s", "c", "a", 500, 900)
        ]
    );
}

#[test]
fn should_join_bursts_into_one_row_when_a_later_span_bridges_them() {
    let mut conn = history::open(&db_path("bridge")).unwrap();
    history::write(
        &mut conn,
        &[
            child("s", "c", "a", 100, 200),
            child("s", "c", "a", 500, 900),
        ],
    )
    .unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 150, 600)]).unwrap();
    assert_eq!(
        history::read(&conn, 0, 1000).unwrap(),
        vec![child("s", "c", "a", 100, 900)]
    );
}

fn wait(writer: &str, start: i64, end: i64) -> switchboard::settled::ClosedWait {
    switchboard::settled::ClosedWait {
        session: "s".into(),
        writer: writer.into(),
        start,
        end,
    }
}

#[test]
fn should_store_and_read_tool_waits_merged_when_they_overlap() {
    let path = db_path("waits");
    let mut conn = history::open(&path).unwrap();
    let settled = |waits| switchboard::settled::Settled {
        tool_waits: waits,
        ..Default::default()
    };
    history::write_settled(
        &mut conn,
        &settled(vec![wait("", 100, 200), wait("kid", 100, 200)]),
    )
    .unwrap();
    history::write_settled(
        &mut conn,
        &settled(vec![wait("", 150, 300), wait("", 500, 600)]),
    )
    .unwrap();
    let stored = history::read_stored(&conn, 0, 1000).unwrap();
    assert_eq!(
        stored.tool_waits,
        vec![
            wait("", 100, 300),
            wait("kid", 100, 200),
            wait("", 500, 600)
        ]
    );
}

#[test]
fn should_read_no_tool_waits_when_the_window_misses_them() {
    let mut conn = history::open(&db_path("waits-window")).unwrap();
    let settled = switchboard::settled::Settled {
        tool_waits: vec![wait("", 100, 200)],
        ..Default::default()
    };
    history::write_settled(&mut conn, &settled).unwrap();
    assert!(
        history::read_stored(&conn, 200, 1000)
            .unwrap()
            .tool_waits
            .is_empty()
    );
}

fn jsonl(rows: &[(&str, &str, &str)]) -> String {
    rows.iter()
        .map(|(kind, time, message)| {
            format!("{{\"type\":\"{kind}\",\"timestamp\":\"{time}\",\"message\":{message}}}\n")
        })
        .collect()
}

#[test]
fn should_replace_legacy_rows_with_bursts_and_add_waits_when_rebuilding_from_transcripts() {
    let path = db_path("rebuild");
    let projects = path.parent().unwrap().join("projects");
    let project = projects.join("-tmp-project");
    std::fs::create_dir_all(project.join("s/subagents")).unwrap();
    let end_turn = "{\"stop_reason\":\"end_turn\",\"content\":[]}";
    let go = "{\"content\":\"go\"}";
    std::fs::write(project.join("s.jsonl"), jsonl(&[
        ("user", "2026-11-05T12:00:00Z", go),
        ("assistant", "2026-11-05T12:01:00Z", "{\"stop_reason\":\"tool_use\",\"content\":[{\"type\":\"tool_use\",\"id\":\"toolu_a\",\"name\":\"Bash\",\"input\":{}}]}"),
        ("user", "2026-11-05T12:06:00Z", "{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_a\",\"content\":\"ok\"}]}"),
        ("assistant", "2026-11-05T12:07:00Z", end_turn),
    ])).unwrap();
    std::fs::write(
        project.join("s/subagents/agent-kid.jsonl"),
        jsonl(&[
            ("user", "2026-11-05T12:00:00Z", go),
            ("assistant", "2026-11-05T12:05:00Z", end_turn),
            ("user", "2026-11-05T15:00:00Z", go),
            ("assistant", "2026-11-05T15:04:00Z", end_turn),
        ]),
    )
    .unwrap();
    let t = 1_793_880_000_000;
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(&format!(
            "CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
                start INTEGER NOT NULL, end INTEGER NOT NULL, suspect INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (session, id));
            INSERT INTO children VALUES ('s', 'kid', 'implementer', {t}, {}, 0);
            INSERT INTO children VALUES ('s', 'gone', 'reviewer', {t}, {}, 0);
            PRAGMA user_version = 8;",
            t + 4 * 3_600_000,
            t + 600_000
        ))
        .unwrap();
    }
    let mut conn = history::open(&path).unwrap();
    let report = rebuild(&mut conn, &projects, t + 86_400_000).unwrap();
    assert_eq!(
        (
            report.sessions,
            report.children,
            report.bursts,
            report.waits,
            report.missing
        ),
        (1, 1, 2, 1, 1)
    );
    let kid: Vec<_> = history::read(&conn, 0, i64::MAX)
        .unwrap()
        .into_iter()
        .filter(|row| row.id == "kid")
        .map(|row| ((row.start - t) / 60_000, (row.end - t) / 60_000, row.label))
        .collect();
    assert_eq!(
        kid,
        [
            (0, 5, "implementer".to_string()),
            (180, 184, "implementer".to_string())
        ]
    );
    assert_eq!(legacy(&conn, "gone"), [true]);
    let waits = history::read_stored(&conn, 0, i64::MAX).unwrap().tool_waits;
    assert_eq!(waits.len(), 1);
    assert_eq!(
        (
            waits[0].writer.as_str(),
            (waits[0].start - t) / 60_000,
            (waits[0].end - t) / 60_000
        ),
        ("", 1, 6)
    );
}

#[test]
fn should_change_nothing_when_rebuilding_twice() {
    let path = db_path("rebuild-twice");
    let projects = path.parent().unwrap().join("projects");
    let project = projects.join("-tmp-project");
    std::fs::create_dir_all(project.join("s/subagents")).unwrap();
    let rows = jsonl(&[
        ("user", "2026-11-05T12:00:00Z", "{\"content\":\"go\"}"),
        (
            "assistant",
            "2026-11-05T12:05:00Z",
            "{\"stop_reason\":\"end_turn\",\"content\":[]}",
        ),
    ]);
    std::fs::write(project.join("s.jsonl"), &rows).unwrap();
    std::fs::write(project.join("s/subagents/agent-kid.jsonl"), &rows).unwrap();
    let t = 1_793_880_000_000;
    let mut conn = history::open(&path).unwrap();
    conn.execute("INSERT INTO subagents (session, id, type, start, end, legacy) VALUES ('s', 'kid', 'x', ?1, ?2, 1)", [t, t + 1_000_000]).unwrap();
    rebuild(&mut conn, &projects, t + 86_400_000).unwrap();
    let once = history::read(&conn, 0, i64::MAX).unwrap();
    let again = rebuild(&mut conn, &projects, t + 86_400_000).unwrap();
    assert_eq!(again.children, 0);
    assert_eq!(history::read(&conn, 0, i64::MAX).unwrap(), once);
}

#[test]
fn should_not_mark_a_registered_workflow_worker_as_legacy_when_migrating() {
    let path = db_path("migrate-worker");
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
                start INTEGER NOT NULL, end INTEGER NOT NULL, suspect INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (session, id));
            CREATE TABLE workflow_workers (session TEXT NOT NULL, id TEXT NOT NULL, workflow TEXT NOT NULL,
                description TEXT NOT NULL, phase TEXT NOT NULL, PRIMARY KEY (session, id));
            INSERT INTO children VALUES ('s', 'worker', 'w', 100, 200, 0);
            INSERT INTO children VALUES ('s', 'kid', 'k', 100, 200, 0);
            INSERT INTO workflow_workers VALUES ('s', 'worker', 'wf_1', '', '');
            PRAGMA user_version = 8;",
        )
        .unwrap();
    }
    let conn = history::open(&path).unwrap();
    assert_eq!(legacy(&conn, "worker"), [false]);
    assert_eq!(legacy(&conn, "kid"), [true]);
}

#[test]
fn should_clear_legacy_without_rewriting_when_the_transcript_is_a_workflow_worker() {
    let path = db_path("rebuild-worker");
    let projects = path.parent().unwrap().join("projects");
    let run = projects.join("-tmp-project/s/subagents/workflows/wf_1");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(projects.join("-tmp-project/s.jsonl"), "").unwrap();
    std::fs::write(
        run.join("agent-worker.jsonl"),
        jsonl(&[("user", "2026-11-05T12:00:00Z", "{\"content\":\"go\"}")]),
    )
    .unwrap();
    let mut conn = history::open(&path).unwrap();
    conn.execute("INSERT INTO subagents (session, id, type, start, end, legacy) VALUES ('s', 'worker', 'w', 100, 9000, 1)", []).unwrap();
    let report = rebuild(&mut conn, &projects, 10_000).unwrap();
    assert_eq!((report.workers, report.missing), (1, 0));
    assert_eq!(
        history::read(&conn, 0, i64::MAX).unwrap(),
        vec![child("s", "worker", "w", 100, 9000)]
    );
    assert_eq!(legacy(&conn, "worker"), [false]);
}

#[test]
fn should_replace_stored_tool_waits_and_purge_only_the_rebuilt_sessions_journaled_ones_when_rebuilding()
 {
    let path = db_path("rebuild-waits");
    let projects = path.parent().unwrap().join("projects");
    let project = projects.join("-tmp-project");
    std::fs::create_dir_all(project.join("s/subagents")).unwrap();
    std::fs::write(project.join("s.jsonl"), jsonl(&[
        ("user", "2026-11-05T12:00:00Z", "{\"content\":\"go\"}"),
        ("assistant", "2026-11-05T12:01:00Z", "{\"stop_reason\":\"tool_use\",\"content\":[{\"type\":\"tool_use\",\"id\":\"toolu_s\",\"name\":\"Bash\",\"input\":{\"command\":\"sleep 1500\"}}]}"),
        ("user", "2026-11-05T12:26:00Z", "{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_s\",\"content\":\"\"}]}"),
        ("assistant", "2026-11-05T12:27:00Z", "{\"stop_reason\":\"end_turn\",\"content\":[]}"),
    ])).unwrap();
    std::fs::write(project.join("s/subagents/agent-kid.jsonl"), jsonl(&[
        ("user", "2026-11-05T12:00:00Z", "{\"content\":\"go\"}"),
        ("assistant", "2026-11-05T12:01:00Z", "{\"stop_reason\":\"tool_use\",\"content\":[{\"type\":\"tool_use\",\"id\":\"toolu_b\",\"name\":\"Bash\",\"input\":{\"command\":\"cargo test\"}}]}"),
        ("user", "2026-11-05T12:09:00Z", "{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_b\",\"content\":\"ok\"}]}"),
        ("assistant", "2026-11-05T12:10:00Z", "{\"stop_reason\":\"end_turn\",\"content\":[]}"),
    ])).unwrap();
    let t = 1_793_880_000_000;
    let mut conn = history::open(&path).unwrap();
    let stale = switchboard::settled::Settled {
        tool_waits: vec![switchboard::settled::ClosedWait {
            session: "s".into(),
            writer: "".into(),
            start: t + 60_000,
            end: t + 1_560_000,
        }],
        ..Default::default()
    };
    history::write_settled(&mut conn, &stale).unwrap();
    conn.execute(
        "INSERT INTO events (at, kind, key, bytes) VALUES (1, 14, NULL, x'00')",
        [],
    )
    .unwrap();
    for session in ["s", "codex-session"] {
        let wait = switchboard::model::events::Event {
            at: 1,
            kind: switchboard::model::events::EventKind::ToolWaitObserved(
                switchboard::model::events::ToolWait {
                    key: switchboard::process::ProcessKey {
                        pid: 1,
                        starttime: 2,
                        boot: 3,
                    }
                    .into(),
                    session: session.into(),
                    writer: String::new(),
                    start: t,
                    end: Some(t + 1),
                },
            ),
        };
        conn.execute(
            "INSERT INTO events (at, kind, key, bytes) VALUES (1, 14, NULL, ?1)",
            [switchboard::wire::encode(&wait).unwrap()],
        )
        .unwrap();
    }
    rebuild(&mut conn, &projects, t + 86_400_000).unwrap();
    let waits: Vec<_> = history::read_stored(&conn, 0, i64::MAX)
        .unwrap()
        .tool_waits
        .into_iter()
        .map(|w| (w.writer, (w.start - t) / 60_000, (w.end - t) / 60_000))
        .collect();
    assert_eq!(waits, [("kid".to_string(), 1, 9)]);
    let journaled: i64 = conn
        .query_row("SELECT count(*) FROM events WHERE kind = 14", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(
        journaled, 1,
        "a session the rebuild never read keeps its journaled waits"
    );
}

fn tool_call(
    writer: &str,
    id: &str,
    start: i64,
    end: i64,
    command: &str,
) -> switchboard::model::events::ToolCall {
    switchboard::model::events::ToolCall {
        session: "s".into(),
        writer: writer.into(),
        id: id.into(),
        start,
        end,
        command: command.into(),
        description: "d".into(),
        category: "cargo test".into(),
    }
}

fn stored_calls(conn: &Connection) -> Vec<(String, String, i64, i64, String)> {
    conn.prepare("SELECT writer, id, start, end, command FROM tool_calls ORDER BY writer, id")
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn should_store_one_row_per_call_when_calls_are_written() {
    let mut conn = history::open(&db_path("calls")).unwrap();
    history::write_calls(
        &mut conn,
        &[
            tool_call("", "a", 100, 200, "cargo test"),
            tool_call("kid", "a", 100, 300, "ls"),
        ],
    )
    .unwrap();
    assert_eq!(
        stored_calls(&conn),
        vec![
            (
                "".to_string(),
                "a".to_string(),
                100,
                200,
                "cargo test".to_string()
            ),
            (
                "kid".to_string(),
                "a".to_string(),
                100,
                300,
                "ls".to_string()
            ),
        ]
    );
    let indexes: i64 = conn
        .query_row("SELECT count(*) FROM pragma_index_list('tool_calls') WHERE name IN ('tool_calls_start', 'tool_calls_category')", [], |row| row.get(0))
        .unwrap();
    assert_eq!(indexes, 2);
}

#[test]
fn should_keep_the_latest_end_when_a_call_is_written_twice_in_any_order() {
    let mut conn = history::open(&db_path("calls-twice")).unwrap();
    history::write_calls(&mut conn, &[tool_call("", "a", 100, 500, "new")]).unwrap();
    history::write_calls(&mut conn, &[tool_call("", "a", 100, 300, "old")]).unwrap();
    assert_eq!(stored_calls(&conn)[0].3, 500);
    assert_eq!(stored_calls(&conn)[0].4, "new");
    history::write_calls(&mut conn, &[tool_call("", "a", 100, 700, "newest")]).unwrap();
    assert_eq!(stored_calls(&conn).len(), 1);
    assert_eq!(stored_calls(&conn)[0].3, 700);
}

#[test]
fn should_write_nothing_when_given_no_calls() {
    let mut conn = history::open(&db_path("calls-none")).unwrap();
    history::write_calls(&mut conn, &[]).unwrap();
    assert!(stored_calls(&conn).is_empty());
}

#[test]
fn should_store_calls_sent_through_the_writer_and_keep_the_latest_end_when_the_channel_closes() {
    let path = db_path("calls-writer");
    let (sender, writer) = history::spawn(path.clone(), RETRY).unwrap();
    sender
        .send(Message::ToolCall(tool_call("", "a", 100, 500, "x")))
        .unwrap();
    sender
        .send(Message::ToolCall(tool_call("", "a", 100, 300, "y")))
        .unwrap();
    sender
        .send(Message::ToolCall(tool_call("kid", "b", 100, 300, "z")))
        .unwrap();
    drop(sender);
    writer.join().unwrap();
    let conn = history::open(&path).unwrap();
    let rows = stored_calls(&conn);
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].3, rows[0].4.as_str()), (500, "x"));
}

#[test]
fn should_add_the_tool_calls_table_and_keep_rows_when_a_version_9_database_is_opened() {
    let path = db_path("migrate-calls");
    {
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
                start INTEGER NOT NULL, end INTEGER NOT NULL, suspect INTEGER NOT NULL DEFAULT 0,
                legacy INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (session, id, start));
            INSERT INTO children VALUES ('s', 'kid', 'k', 100, 200, 0, 0);
            PRAGMA user_version = 9;",
        )
        .unwrap();
    }
    let mut conn = history::open(&path).unwrap();
    assert_eq!(version(&conn), 12);
    assert_eq!(history::read(&conn, 0, 1000).unwrap().len(), 1);
    history::write_calls(&mut conn, &[tool_call("", "a", 1, 2, "ls")]).unwrap();
    assert_eq!(stored_calls(&conn).len(), 1);
}

fn bash_use(minute: &str, id: &str, command: &str) -> (&'static str, String, String) {
    (
        "assistant",
        format!("2026-11-05T{minute}Z"),
        format!(
            "{{\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"{id}\",\"name\":\"Bash\",\"input\":{{\"command\":\"{command}\",\"description\":\"desc\"}}}}]}}"
        ),
    )
}

fn tool_result_row(minute: &str, id: &str) -> (&'static str, String, String) {
    (
        "user",
        format!("2026-11-05T{minute}Z"),
        format!(
            "{{\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"{id}\",\"content\":\"ok\"}}]}}"
        ),
    )
}

fn plain(kind: &'static str, minute: &str, message: &str) -> (&'static str, String, String) {
    (kind, format!("2026-11-05T{minute}Z"), message.to_string())
}

fn write_jsonl(path: &Path, rows: &[(&'static str, String, String)]) {
    let borrowed: Vec<(&str, &str, &str)> = rows
        .iter()
        .map(|(a, b, c)| (*a, b.as_str(), c.as_str()))
        .collect();
    std::fs::write(path, jsonl(&borrowed)).unwrap();
}

#[test]
fn should_replace_stored_tool_calls_with_those_from_root_and_subagent_transcripts_when_rebuilding()
{
    let path = db_path("rebuild-calls");
    let projects = path.parent().unwrap().join("projects");
    let project = projects.join("-tmp-project");
    std::fs::create_dir_all(project.join("s/subagents")).unwrap();
    let go = "{\"content\":\"go\"}";
    let end_turn = "{\"stop_reason\":\"end_turn\",\"content\":[]}";
    write_jsonl(
        &project.join("s.jsonl"),
        &[
            plain("user", "12:00:00", go),
            bash_use("12:01:00", "toolu_a", "cd x && cargo test"),
            tool_result_row("12:06:00", "toolu_a"),
            bash_use("12:06:10", "toolu_quick", "ls"),
            tool_result_row("12:06:12", "toolu_quick"),
            plain("assistant", "12:07:00", end_turn),
        ],
    );
    write_jsonl(
        &project.join("s/subagents/agent-kid.jsonl"),
        &[
            plain("user", "12:00:00", go),
            bash_use("12:01:00", "toolu_b", "npm run build"),
            tool_result_row("12:03:00", "toolu_b"),
            plain("assistant", "12:04:00", end_turn),
        ],
    );
    let t = 1_793_880_000_000;
    let mut conn = history::open(&path).unwrap();
    history::write_calls(
        &mut conn,
        &[tool_call("", "stale", t, t + 1_000_000, "old")],
    )
    .unwrap();
    let report = rebuild(&mut conn, &projects, t + 86_400_000).unwrap();
    assert_eq!(report.calls, 2);
    let rows = stored_calls(&conn);
    assert_eq!(
        rows.iter()
            .map(|r| (r.0.as_str(), r.1.as_str(), r.4.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("", "toolu_a", "cd x && cargo test"),
            ("kid", "toolu_b", "npm run build"),
        ]
    );
    let category: String = conn
        .query_row(
            "SELECT category FROM tool_calls WHERE id = 'toolu_a'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(category, "cargo test");
    rebuild(&mut conn, &projects, t + 86_400_000).unwrap();
    assert_eq!(stored_calls(&conn), rows);
}

#[test]
fn should_read_tool_calls_overlapping_the_window_when_reading_stored() {
    let mut conn = history::open(&db_path("stored-calls")).unwrap();
    history::write_calls(
        &mut conn,
        &[
            tool_call("", "a", 100, 200, "before"),
            tool_call("", "b", 150, 300, "inside"),
            tool_call("kid", "c", 250, 900, "straddles"),
            tool_call("", "d", 400, 500, "after"),
        ],
    )
    .unwrap();
    let commands: Vec<_> = history::read_stored(&conn, 200, 400)
        .unwrap()
        .tool_calls
        .into_iter()
        .map(|c| c.command)
        .collect();
    assert_eq!(commands, ["inside", "straddles"]);
}

#[test]
fn should_read_wait_inputs_with_permission_projects_and_attention_when_history_has_them() {
    let mut conn = history::open(&db_path("wait-inputs")).unwrap();
    let key: switchboard::model::agents::AgentKey = switchboard::process::ProcessKey {
        pid: 7,
        starttime: 1,
        boot: 1,
    }
    .into();
    let settled = switchboard::settled::Settled {
        agents: vec![switchboard::settled::AgentRow {
            key,
            harness: "claude".into(),
            project: "alpha".into(),
            title: "t".into(),
            session: Some("s".into()),
            observed_at: 0,
            ended_at: None,
            cwd: None,
            parent: None,
        }],
        runs: vec![
            switchboard::settled::RunRow {
                key,
                session: "s".into(),
                start: 100,
                end: 200,
                status: 1,
            },
            switchboard::settled::RunRow {
                key,
                session: "s".into(),
                start: 200,
                end: 300,
                status: 3,
            },
        ],
        attention: vec![switchboard::settled::ClosedAttention {
            session: "s".into(),
            id: "kid".into(),
            start: 250,
            end: 280,
            user_input: false,
            placeholder: false,
        }],
        ..Default::default()
    };
    history::write_settled(&mut conn, &settled).unwrap();
    history::write_calls(&mut conn, &[tool_call("", "a", 150, 260, "x")]).unwrap();
    let inputs = history::read_wait_inputs(&conn, 0, 1000).unwrap();
    assert_eq!(inputs.calls.len(), 1);
    assert_eq!(
        inputs.permission,
        [
            ("s".to_string(), "".to_string(), 200, 300),
            ("s".to_string(), "kid".to_string(), 250, 280)
        ]
    );
    assert_eq!(inputs.projects.get("s").map(String::as_str), Some("alpha"));
    let empty = history::read_wait_inputs(&conn, 5000, 6000).unwrap();
    assert!(empty.calls.is_empty() && empty.permission.is_empty());
}

#[test]
fn should_return_empty_wait_inputs_when_the_history_file_is_missing() {
    let path = db_path("wait-inputs-missing");
    let inputs = history::read_wait_inputs_file(&path, 0, 1000);
    assert!(inputs.calls.is_empty());
}

fn rebuild(
    conn: &mut Connection,
    projects: &Path,
    now: i64,
) -> rusqlite::Result<history::rebuild::Report> {
    let mut report = history::rebuild::Report::default();
    switchboard::claude::rebuild::rebuild(conn, projects, now, &mut report)?;
    Ok(report)
}
