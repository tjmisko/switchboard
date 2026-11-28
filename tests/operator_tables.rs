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
}

#[cfg(not(feature = "attention"))]
#[test]
fn should_not_create_the_edge_tables_when_the_attention_feature_is_off() {
    let conn = open(&common::temp("operator-tables-off").join("history.sqlite")).unwrap();
    for table in TABLES {
        assert!(!present(&conn, table), "{table}");
    }
}
