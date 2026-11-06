use crate::children::Closed;
use rusqlite::{Connection, params};
use std::path::Path;

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS children (
            session TEXT NOT NULL,
            id TEXT NOT NULL,
            label TEXT NOT NULL,
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            PRIMARY KEY (session, id)
        );
        CREATE INDEX IF NOT EXISTS children_start ON children (start);
        CREATE INDEX IF NOT EXISTS children_end ON children (end);
        PRAGMA user_version = 1;",
    )?;
    Ok(conn)
}

pub fn write(conn: &mut Connection, closed: &[Closed]) -> rusqlite::Result<()> {
    if closed.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    {
        let mut upsert = tx.prepare_cached(
            "INSERT INTO children (session, id, label, start, end)
            VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT (session, id) DO UPDATE SET
                start = min(start, excluded.start),
                end = max(end, excluded.end),
                label = CASE WHEN excluded.label = '' THEN label ELSE excluded.label END",
        )?;
        for child in closed {
            upsert.execute(params![
                child.session,
                child.id,
                child.label,
                child.start,
                child.end
            ])?;
        }
    }
    tx.commit()
}

pub fn read(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Vec<Closed>> {
    let mut select = conn.prepare_cached(
        "SELECT session, id, label, start, end FROM children
        WHERE start < ?2 AND end > ?1
        ORDER BY start, session, id",
    )?;
    select
        .query_map(params![window_start, window_end], |row| {
            Ok(Closed {
                session: row.get(0)?,
                id: row.get(1)?,
                label: row.get(2)?,
                start: row.get(3)?,
                end: row.get(4)?,
            })
        })?
        .collect()
}
