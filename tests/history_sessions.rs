#![cfg(feature = "history")]
mod common;

use rusqlite::Connection;
use std::path::PathBuf;
use switchboard::{
    history,
    model::agents::AgentKey,
    model::events::Usage,
    process::ProcessKey,
    settled::{AgentRow, BindingChange, SessionRow, Settled},
};

fn db_path(name: &str) -> PathBuf {
    let dir = common::scratch(format!(
        "switchboard-sessions-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("history.sqlite")
}

const V10: &str = "
    CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
        start INTEGER NOT NULL, end INTEGER NOT NULL, suspect INTEGER NOT NULL DEFAULT 0,
        legacy INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (session, id, start));
    CREATE TABLE agents (pid INTEGER NOT NULL, starttime INTEGER NOT NULL, boot BLOB NOT NULL,
        harness TEXT NOT NULL, project TEXT NOT NULL, title TEXT NOT NULL, session TEXT,
        observed_at INTEGER NOT NULL, ended_at INTEGER, PRIMARY KEY (pid, starttime, boot));
    CREATE TABLE runs (pid INTEGER NOT NULL, starttime INTEGER NOT NULL, boot BLOB NOT NULL,
        session TEXT NOT NULL, start INTEGER NOT NULL, end INTEGER NOT NULL, status INTEGER NOT NULL,
        PRIMARY KEY (pid, starttime, boot, session, start));
    CREATE TABLE usage (session TEXT NOT NULL, message TEXT NOT NULL, event_at INTEGER NOT NULL,
        at INTEGER NOT NULL, pid INTEGER NOT NULL, starttime INTEGER NOT NULL, boot BLOB NOT NULL,
        model TEXT NOT NULL, input INTEGER NOT NULL, output INTEGER NOT NULL,
        cache_read INTEGER NOT NULL, cache_create INTEGER NOT NULL, cost_micros INTEGER,
        PRIMARY KEY (session, message));
    CREATE TABLE child_attention (session TEXT NOT NULL, id TEXT NOT NULL, start INTEGER NOT NULL,
        end INTEGER NOT NULL, user_input INTEGER NOT NULL, placeholder INTEGER NOT NULL,
        PRIMARY KEY (session, id, start));
    CREATE TABLE activity_edges (at INTEGER NOT NULL, active INTEGER NOT NULL, UNIQUE (at, active));
    CREATE TABLE focus_edges (at INTEGER NOT NULL, target INTEGER NOT NULL, pid INTEGER NOT NULL DEFAULT 0,
        starttime INTEGER NOT NULL DEFAULT 0, boot BLOB NOT NULL DEFAULT x'', host TEXT NOT NULL DEFAULT '',
        remote_boot TEXT NOT NULL DEFAULT '', UNIQUE (at, target, pid, starttime, boot, host, remote_boot));
    INSERT INTO children VALUES ('s1', 'kid', 'Explore', 100, 200, 0, 0), ('s1', 'wf_1', 'flow', 100, 300, 0, 0);
    PRAGMA user_version = 10;";

fn v10(name: &str, rows: &str) -> PathBuf {
    let path = db_path(name);
    let old = Connection::open(&path).unwrap();
    old.execute_batch(V10).unwrap();
    old.execute_batch(rows).unwrap();
    path
}

fn count(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

fn bindings(conn: &Connection, session: &str) -> Vec<(i32, i64, Option<i64>)> {
    conn.prepare("SELECT pid, start, end FROM bindings WHERE session = ?1 ORDER BY start, pid")
        .unwrap()
        .query_map([session], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

const BOOT: &str = "x'01'";
const REPORTED: &str = "x'ffffffffffffffffffffffffffffffff'";

fn history_rows() -> String {
    format!(
        "INSERT INTO agents VALUES
            (1, 10, {BOOT}, 'claude', 'alpha', 'one', 's1', 0, 900),
            (2, 10, {BOOT}, 'claude', 'alpha', 'two', 's1', 1000, 2000),
            (3, 10, {BOOT}, 'codex', 'beta', 'three', 's3', 3000, NULL),
            (4, 10, {REPORTED}, 'sidecar', 'gamma', 'four', 'r1', 0, NULL);
        INSERT INTO runs VALUES
            (1, 10, {BOOT}, 's1', 0, 100, 1),
            (1, 10, {BOOT}, 's1', 100, 200, 2),
            (1, 10, {BOOT}, 's1', 200, 300, 3),
            (1, 10, {BOOT}, 's2', 300, 400, 1),
            (1, 10, {BOOT}, 's2', 400, 500, 3),
            (1, 10, {BOOT}, 's1', 500, 600, 1),
            (2, 10, {BOOT}, 's1', 1000, 1500, 1),
            (3, 10, {BOOT}, 's3', 3000, 3100, 1),
            (3, 10, {BOOT}, 's3', 3100, 3200, 3),
            (4, 10, {REPORTED}, 'r1', 0, 50, 1);
        INSERT INTO usage VALUES
            ('s1', 'a', 10, 10, 1, 10, {BOOT}, 'opus', 1, 1, 0, 0, NULL),
            ('s1', 'b', 20, 20, 1, 10, {BOOT}, 'sonnet', 1, 1, 0, 0, NULL);"
    )
}

#[test]
fn should_keep_every_row_when_a_version_10_database_is_migrated() {
    let path = v10("keep", &history_rows());
    let conn = history::open(&path).unwrap();
    assert_eq!(count(&conn, "PRAGMA user_version"), 11);
    assert_eq!(count(&conn, "SELECT count(*) FROM harness_processes"), 4);
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM harness_processes WHERE title = 'two' AND session = 's1'"
        ),
        1
    );
    assert_eq!(count(&conn, "SELECT count(*) FROM subagents"), 2);
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM subagents WHERE id = 'kid' AND type = 'Explore'"
        ),
        1
    );
    assert_eq!(count(&conn, "SELECT count(*) FROM runs"), 10);
    assert_eq!(
        count(&conn, "SELECT count(*) FROM usage WHERE provider IS NULL"),
        2
    );
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM sqlite_master WHERE name IN ('agents', 'children')"
        ),
        0
    );
}

#[test]
fn should_make_one_binding_per_process_and_session_stretch_when_backfilling_from_runs() {
    let conn = history::open(&v10("stretches", &history_rows())).unwrap();
    assert_eq!(
        bindings(&conn, "s1"),
        [
            (1, 0, Some(300)),
            (1, 500, Some(600)),
            (2, 1000, Some(1500))
        ]
    );
    assert_eq!(bindings(&conn, "s2"), [(1, 300, Some(500))]);
    assert_eq!(count(&conn, "SELECT count(*) FROM bindings"), 5);
}

#[test]
fn should_leave_the_last_stretch_open_when_the_process_has_not_ended() {
    let conn = history::open(&v10("open-last", &history_rows())).unwrap();
    assert_eq!(bindings(&conn, "s3"), [(3, 3000, None)]);
}

#[test]
fn should_not_bind_a_reported_agent_when_backfilling() {
    let conn = history::open(&v10("reported", &history_rows())).unwrap();
    assert!(bindings(&conn, "r1").is_empty());
    assert_eq!(
        count(
            &conn,
            "SELECT count(*) FROM harness_sessions WHERE session = 'r1'"
        ),
        1
    );
}

#[test]
fn should_make_one_harness_session_per_session_when_backfilling_from_runs() {
    let conn = history::open(&v10("sessions", &history_rows())).unwrap();
    assert_eq!(count(&conn, "SELECT count(*) FROM harness_sessions"), 4);
    let row: (String, String, Option<String>, i64, i64) = conn
        .query_row(
            "SELECT harness, project, model, first_seen, last_seen FROM harness_sessions WHERE session = 's1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap();
    assert_eq!(
        row,
        (
            "claude".into(),
            "alpha".into(),
            Some("sonnet".into()),
            0,
            1500
        )
    );
}

#[test]
fn should_change_nothing_when_the_migration_runs_twice() {
    let path = v10("twice", &history_rows());
    drop(history::open(&path).unwrap());
    let conn = history::open(&path).unwrap();
    let before = (
        count(&conn, "SELECT count(*) FROM bindings"),
        count(&conn, "SELECT count(*) FROM harness_sessions"),
        count(&conn, "SELECT count(*) FROM harness_processes"),
        count(&conn, "SELECT count(*) FROM subagents"),
    );
    conn.execute_batch("PRAGMA user_version = 10").unwrap();
    drop(conn);
    let conn = history::open(&path).unwrap();
    let after = (
        count(&conn, "SELECT count(*) FROM bindings"),
        count(&conn, "SELECT count(*) FROM harness_sessions"),
        count(&conn, "SELECT count(*) FROM harness_processes"),
        count(&conn, "SELECT count(*) FROM subagents"),
    );
    assert_eq!(before, after);
    assert_eq!(before, (5, 4, 4, 2));
    assert_eq!(count(&conn, "PRAGMA user_version"), 11);
}

#[test]
fn should_migrate_when_a_version_10_database_has_no_runs() {
    let conn = history::open(&v10("empty-runs", "")).unwrap();
    assert_eq!(count(&conn, "PRAGMA user_version"), 11);
    assert_eq!(count(&conn, "SELECT count(*) FROM bindings"), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM harness_sessions"), 0);
    assert_eq!(count(&conn, "SELECT count(*) FROM subagents"), 2);
}

#[test]
fn should_roll_the_whole_migration_back_when_a_step_fails() {
    let path = db_path("rollback");
    let old = Connection::open(&path).unwrap();
    old.execute_batch(V10).unwrap();
    old.execute_batch("DROP TABLE agents; CREATE TABLE agents (pid INTEGER, session TEXT);")
        .unwrap();
    old.execute_batch("INSERT INTO agents VALUES (1, 's')")
        .unwrap();
    drop(old);
    assert!(history::open(&path).is_err());
    let old = Connection::open(&path).unwrap();
    assert_eq!(count(&old, "PRAGMA user_version"), 10);
    assert_eq!(count(&old, "SELECT count(*) FROM children"), 2);
    assert_eq!(count(&old, "SELECT count(*) FROM subagents"), 0);
}

fn key(pid: i32) -> AgentKey {
    ProcessKey {
        pid,
        starttime: 5,
        boot: 1,
    }
    .into()
}

fn open_binding(session: &str, pid: i32, start: i64, source: &'static str) -> BindingChange {
    BindingChange::Open {
        session: session.into(),
        key: key(pid),
        start,
        source,
    }
}

fn close_binding(session: &str, pid: i32, end: i64) -> BindingChange {
    BindingChange::Close {
        session: session.into(),
        key: key(pid),
        end,
    }
}

fn write(conn: &mut Connection, bindings: Vec<BindingChange>) {
    history::write_settled(
        conn,
        &Settled {
            bindings,
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
fn should_hold_one_binding_open_when_the_same_open_arrives_twice() {
    let mut conn = history::open(&db_path("open-twice")).unwrap();
    write(&mut conn, vec![open_binding("s", 7, 10, "hook")]);
    write(
        &mut conn,
        vec![
            open_binding("s", 7, 10, "hook"),
            open_binding("s", 7, 40, "session_file"),
        ],
    );
    assert_eq!(bindings(&conn, "s"), [(7, 10, None)]);
}

#[test]
fn should_close_one_binding_and_open_the_next_when_a_process_clears_its_session() {
    let mut conn = history::open(&db_path("clear")).unwrap();
    write(
        &mut conn,
        vec![
            open_binding("a", 7, 10, "hook"),
            close_binding("a", 7, 50),
            open_binding("b", 7, 50, "hook"),
        ],
    );
    assert_eq!(bindings(&conn, "a"), [(7, 10, Some(50))]);
    assert_eq!(bindings(&conn, "b"), [(7, 50, None)]);
}

#[test]
fn should_open_a_binding_on_a_new_process_when_a_session_is_resumed() {
    let mut conn = history::open(&db_path("resume")).unwrap();
    write(
        &mut conn,
        vec![open_binding("s", 7, 10, "hook"), close_binding("s", 7, 30)],
    );
    write(&mut conn, vec![open_binding("s", 8, 60, "hook")]);
    assert_eq!(bindings(&conn, "s"), [(7, 10, Some(30)), (8, 60, None)]);
}

#[test]
fn should_close_the_victims_binding_when_a_second_process_takes_the_session() {
    let mut conn = history::open(&db_path("takeover")).unwrap();
    write(&mut conn, vec![open_binding("s", 7, 10, "hook")]);
    write(
        &mut conn,
        vec![close_binding("s", 7, 50), open_binding("s", 8, 50, "hook")],
    );
    assert_eq!(bindings(&conn, "s"), [(7, 10, Some(50)), (8, 50, None)]);
}

#[test]
fn should_not_end_a_binding_before_it_starts_when_the_close_is_early() {
    let mut conn = history::open(&db_path("early-close")).unwrap();
    write(
        &mut conn,
        vec![open_binding("s", 7, 100, "hook"), close_binding("s", 7, 40)],
    );
    assert_eq!(bindings(&conn, "s"), [(7, 100, Some(100))]);
}

#[test]
fn should_ignore_a_close_when_no_binding_is_open() {
    let mut conn = history::open(&db_path("close-none")).unwrap();
    write(&mut conn, vec![close_binding("s", 7, 40)]);
    assert!(bindings(&conn, "s").is_empty());
}

fn session_row(session: &str) -> SessionRow {
    SessionRow {
        session: session.into(),
        harness: "claude".into(),
        provider: None,
        model: None,
        parent_session: None,
        parent_kind: None,
        project: "p".into(),
        title: "t".into(),
        seen: 10,
    }
}

fn sessions_of(
    conn: &Connection,
    session: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    i64,
) {
    conn.query_row(
        "SELECT provider, model, parent_session, parent_kind, first_seen, last_seen
        FROM harness_sessions WHERE session = ?1",
        [session],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        },
    )
    .unwrap()
}

#[test]
fn should_record_the_parent_session_when_a_nested_session_is_written() {
    let mut conn = history::open(&db_path("nested")).unwrap();
    let nested = SessionRow {
        parent_session: Some("outer".into()),
        parent_kind: Some("nested".into()),
        ..session_row("inner")
    };
    history::write_settled(
        &mut conn,
        &Settled {
            sessions: vec![nested],
            ..Default::default()
        },
    )
    .unwrap();
    history::write_settled(
        &mut conn,
        &Settled {
            sessions: vec![session_row("inner")],
            ..Default::default()
        },
    )
    .unwrap();
    let row = sessions_of(&conn, "inner");
    assert_eq!(
        (row.2.as_deref(), row.3.as_deref()),
        (Some("outer"), Some("nested"))
    );
}

#[test]
fn should_keep_the_latest_model_and_widen_the_seen_range_when_a_session_is_written_again() {
    let mut conn = history::open(&db_path("session-update")).unwrap();
    let first = SessionRow {
        model: Some("opus".into()),
        provider: Some("anthropic".into()),
        ..session_row("s")
    };
    let later = SessionRow {
        model: Some("sonnet".into()),
        seen: 90,
        ..session_row("s")
    };
    let older = SessionRow {
        seen: 5,
        ..session_row("s")
    };
    for row in [first, later, older] {
        history::write_settled(
            &mut conn,
            &Settled {
                sessions: vec![row],
                ..Default::default()
            },
        )
        .unwrap();
    }
    let row = sessions_of(&conn, "s");
    assert_eq!(
        (row.0.as_deref(), row.1.as_deref(), row.4, row.5),
        (Some("anthropic"), Some("sonnet"), 5, 90)
    );
}

#[test]
fn should_write_the_cwd_and_parent_process_when_a_process_row_is_written() {
    let mut conn = history::open(&db_path("process-parent")).unwrap();
    let row = AgentRow {
        key: key(8),
        harness: "codex".into(),
        project: "p".into(),
        title: "t".into(),
        session: Some("inner".into()),
        observed_at: 1,
        ended_at: None,
        cwd: Some("/work".into()),
        parent: Some(key(7)),
    };
    history::write_settled(
        &mut conn,
        &Settled {
            agents: vec![row],
            ..Default::default()
        },
    )
    .unwrap();
    let (cwd, parent): (Option<String>, Option<i32>) = conn
        .query_row(
            "SELECT cwd, parent_pid FROM harness_processes WHERE pid = 8",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((cwd.as_deref(), parent), (Some("/work"), Some(7)));
}

#[test]
fn should_persist_the_usage_provider_when_usage_is_written() {
    let mut conn = history::open(&db_path("usage-provider")).unwrap();
    let usage = |message: &str, provider: Option<&str>| Usage {
        at: 10,
        key: key(7),
        session: "s".into(),
        message: message.into(),
        child: None,
        model: "m".into(),
        provider: provider.map(Into::into),
        tokens: [1, 2, 3, 4],
        cost_micros: None,
    };
    let reports = [(10, usage("a", Some("bedrock"))), (10, usage("b", None))];
    history::write_usage(&mut conn, &reports).unwrap();
    let read = history::read_usage(&conn, 0, 100).unwrap();
    assert_eq!(
        read.iter()
            .map(|u| u.provider.as_deref())
            .collect::<Vec<_>>(),
        [Some("bedrock"), None]
    );
}

#[test]
fn should_read_the_old_table_names_when_a_version_10_file_is_opened_read_only() {
    let path = v10("readonly-v10", &history_rows());
    let stored = history::read_stored_file(&path, 0, 10_000);
    assert_eq!(stored.agents.len(), 4);
    assert_eq!(stored.children.len(), 1);
    assert_eq!(
        count(&Connection::open(&path).unwrap(), "PRAGMA user_version"),
        10
    );
}

#[test]
#[ignore = "needs SWITCHBOARD_H3_DB, a copy of a real version 10 database"]
fn should_migrate_a_copy_of_a_real_database_quickly() {
    let path = PathBuf::from(std::env::var_os("SWITCHBOARD_H3_DB").expect("SWITCHBOARD_H3_DB"));
    let started = std::time::Instant::now();
    let conn = history::open(&path).unwrap();
    println!("migrated in {:?}", started.elapsed());
    for table in [
        "harness_processes",
        "harness_sessions",
        "bindings",
        "subagents",
        "runs",
        "usage",
    ] {
        println!(
            "{table}: {}",
            count(&conn, &format!("SELECT count(*) FROM {table}"))
        );
    }
    drop(conn);
    let started = std::time::Instant::now();
    drop(history::open(&path).unwrap());
    println!("reopened in {:?}", started.elapsed());
}
