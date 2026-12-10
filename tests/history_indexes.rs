#![cfg(feature = "history")]
mod common;

use rusqlite::Connection;

fn plan(conn: &Connection, sql: &str) -> String {
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.join("\n")
}

fn open(name: &str) -> Connection {
    let path = common::temp(name).join("history.sqlite");
    switchboard::history::open(&path).unwrap()
}

#[test]
fn should_use_the_harness_processes_session_index_when_looking_up_one_session() {
    let conn = open("indexes-agents-session");
    let plan = plan(
        &conn,
        "SELECT * FROM harness_processes WHERE session = 'abc'",
    );
    assert!(
        plan.contains("USING INDEX harness_processes_session"),
        "{plan}"
    );
}

#[test]
fn should_use_the_runs_session_index_when_looking_up_one_session() {
    let conn = open("indexes-runs-session");
    let plan = plan(&conn, "SELECT * FROM runs WHERE session = 'abc'");
    assert!(plan.contains("USING INDEX runs_session"), "{plan}");
}

#[test]
fn should_use_the_harness_processes_observed_at_index_when_ordering_by_observation_time() {
    let conn = open("indexes-agents-observed");
    let plan = plan(
        &conn,
        "SELECT * FROM harness_processes ORDER BY observed_at",
    );
    assert!(
        plan.contains("USING INDEX harness_processes_observed_at"),
        "{plan}"
    );
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[test]
fn should_keep_the_indexes_and_the_data_when_the_schema_is_applied_twice() {
    let path = common::temp("indexes-twice").join("history.sqlite");
    let conn = switchboard::history::open(&path).unwrap();
    conn.execute(
        "INSERT INTO runs (pid, starttime, boot, session, start, end, status) VALUES (1, 2, x'00', 's', 0, 1, 0)",
        [],
    )
    .unwrap();
    drop(conn);
    let conn = switchboard::history::open(&path).unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type = 'index'
             AND name IN ('harness_processes_session', 'runs_session', 'harness_processes_observed_at')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 3);
    let rows: i64 = conn
        .query_row("SELECT count(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

#[test]
fn should_report_schema_version_12_when_a_fresh_database_is_opened() {
    let conn = open("indexes-version");
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);
}
