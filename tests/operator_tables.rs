#![cfg(feature = "history")]
mod common;

use rusqlite::Connection;
use switchboard::history::open;

const TABLES: [&str; 3] = ["window_edges", "input_edges", "reader_edges"];

fn present(conn: &Connection, table: &str) -> bool {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |r| r.get::<_, i64>(0),
    )
    .unwrap()
        == 1
}

#[cfg(feature = "attention")]
#[test]
fn should_create_the_edge_tables_when_the_attention_feature_is_on() {
    let conn = open(&common::temp("operator-tables-on").join("history.sqlite")).unwrap();
    for table in TABLES {
        assert!(present(&conn, table), "{table}");
    }
}

#[cfg(feature = "attention")]
#[test]
fn should_create_the_edge_tables_when_an_older_database_is_opened_with_the_feature() {
    let path = common::temp("operator-tables-upgrade").join("history.sqlite");
    drop(open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("DROP TABLE window_edges; DROP TABLE input_edges; DROP TABLE reader_edges")
        .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    for table in TABLES {
        assert!(present(&conn, table), "{table}");
    }
}

#[cfg(feature = "attention")]
#[test]
fn should_store_each_attention_edge_once_when_it_is_written_twice() {
    use switchboard::history::Edge;
    use switchboard::model::events::WindowContext;
    use switchboard::settled::Settled;
    let mut conn = open(&common::temp("operator-tables-write").join("history.sqlite")).unwrap();
    let edges = vec![
        (
            10,
            Edge::Window(WindowContext {
                app: "foot".into(),
                pid: 3,
                project: Some("/p".into()),
            }),
        ),
        (
            11,
            Edge::Window(WindowContext {
                app: "firefox".into(),
                pid: 4,
                project: None,
            }),
        ),
        (12, Edge::Input(false)),
        (
            13,
            Edge::ReaderAttach {
                pid: 5,
                starttime: 6,
                window: 2,
                resource: "/r/a.md".into(),
                title: "A".into(),
                agent: Some("claude".into()),
                session: Some("s".into()),
            },
        ),
        (14, Edge::ReaderDetach { pid: 5 }),
    ];
    for _ in 0..2 {
        let settled = Settled {
            attention_edges: edges.clone(),
            ..Settled::default()
        };
        switchboard::history::write_settled(&mut conn, &settled).unwrap();
    }
    let count = |table: &str| {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    assert_eq!(
        (
            count("window_edges"),
            count("input_edges"),
            count("reader_edges")
        ),
        (2, 1, 2)
    );
    let project: String = conn
        .query_row("SELECT project FROM window_edges WHERE at = 11", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(project, "");
    let reader: (i64, String, String) = conn
        .query_row(
            "SELECT \"window\", resource, title FROM reader_edges WHERE attached = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(reader, (2, "/r/a.md".into(), "A".into()));
}

#[cfg(feature = "attention")]
fn reader_columns(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT name FROM pragma_table_info('reader_edges')")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[cfg(feature = "attention")]
#[test]
fn should_add_the_window_resource_and_title_columns_when_an_older_reader_table_is_opened() {
    let path = common::temp("operator-tables-reader-columns").join("history.sqlite");
    drop(open(&path).unwrap());
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(
        "DROP TABLE reader_edges;
        CREATE TABLE reader_edges (
            at INTEGER NOT NULL,
            attached INTEGER NOT NULL,
            pid INTEGER NOT NULL,
            starttime INTEGER NOT NULL DEFAULT 0,
            agent TEXT NOT NULL DEFAULT '',
            session TEXT NOT NULL DEFAULT '',
            UNIQUE (at, attached, pid, starttime, agent, session)
        );
        INSERT INTO reader_edges (at, attached, pid, starttime, agent, session) VALUES (1, 1, 5, 6, 'claude', 's');",
    )
    .unwrap();
    drop(conn);
    let conn = open(&path).unwrap();
    let columns = reader_columns(&conn);
    for column in ["window", "resource", "title"] {
        assert!(columns.iter().any(|c| c == column), "{columns:?}");
    }
    let old: (i64, String, String) = conn
        .query_row(
            "SELECT \"window\", resource, title FROM reader_edges WHERE at = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(old, (0, String::new(), String::new()));
    drop(conn);
    let columns = reader_columns(&open(&path).unwrap());
    assert_eq!(columns.len(), 9, "{columns:?}");
}

#[cfg(not(feature = "attention"))]
#[test]
fn should_not_create_the_edge_tables_when_the_attention_feature_is_off() {
    let conn = open(&common::temp("operator-tables-off").join("history.sqlite")).unwrap();
    for table in TABLES {
        assert!(!present(&conn, table), "{table}");
    }
}

#[cfg(feature = "attention")]
#[test]
fn should_read_reader_edges_for_a_window_with_the_attach_held_at_its_start() {
    use switchboard::history::Edge;
    use switchboard::settled::Settled;
    let path = common::temp("operator-tables-reader-read").join("history.sqlite");
    let mut conn = open(&path).unwrap();
    let attach = |pid: i32, session: &str| Edge::ReaderAttach {
        pid,
        starttime: 1,
        window: 4,
        resource: format!("/{session}.md"),
        title: session.to_uppercase(),
        agent: Some("claude".into()),
        session: Some(session.into()),
    };
    let edges = vec![
        (100, attach(5, "early")),
        (200, Edge::ReaderDetach { pid: 5 }),
        (300, attach(6, "held")),
        (1_500, attach(7, "inside")),
        (5_000, Edge::ReaderDetach { pid: 7 }),
    ];
    let settled = Settled {
        attention_edges: edges.clone(),
        ..Settled::default()
    };
    switchboard::history::write_settled(&mut conn, &settled).unwrap();
    drop(conn);
    let stored = switchboard::history::read_stored_file(&path, 1_000, 2_000);
    assert_eq!(stored.readers, vec![edges[2].clone(), edges[3].clone()]);
}
