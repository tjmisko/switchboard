use crate::{model::bursts::Entry, settled::ClosedWait, wire};
use rusqlite::{Connection, params};

const TOOL_WAIT_KIND: u8 = 14;

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub sessions: usize,
    pub children: usize,
    pub workers: usize,
    pub bursts: usize,
    pub waits: usize,
    pub calls: usize,
    pub missing: usize,
}

pub fn forget_journaled_waits(conn: &mut Connection, sessions: &[String]) -> rusqlite::Result<()> {
    let rows: Vec<(i64, Vec<u8>)> = conn
        .prepare("SELECT seq, bytes FROM events WHERE kind = ?1")?
        .query_map(params![TOOL_WAIT_KIND], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let tx = conn.transaction()?;
    for (seq, bytes) in rows {
        let keep = match wire::decode(&bytes).map(|event| event.kind) {
            Ok(crate::model::events::EventKind::ToolWaitObserved(wait)) => {
                !sessions.contains(&wait.session)
            }
            _ => false,
        };
        if !keep {
            tx.execute("DELETE FROM events WHERE seq = ?1", params![seq])?;
        }
    }
    tx.commit()
}

pub fn closed_waits(found: &[Entry], now: i64, session: &str, writer: &str) -> Vec<ClosedWait> {
    crate::model::bursts::segment(found, now)
        .waits
        .into_iter()
        .filter_map(|wait| {
            Some(ClosedWait {
                session: session.into(),
                writer: writer.into(),
                start: wait.start,
                end: wait.end?,
            })
        })
        .collect()
}
