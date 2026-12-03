//! Persisted events: which are kept, how they are written, and the replay at start.

use crate::{
    model::events::{Event, EventKind},
    model::agents::AgentKey,
    model::switchboard::Switchboard,
};
#[cfg(feature = "history")]
use crate::wire;
#[cfg(feature = "history")]
use rusqlite::{Connection, params};

pub const RETAIN_MS: i64 = 14 * 24 * 60 * 60 * 1000;
pub const DEAD_RETAIN_MS: i64 = 24 * 60 * 60 * 1000;
#[cfg(feature = "history")]
const TICK_KIND: u8 = 4;

pub type Entry = (Option<AgentKey>, Event);

pub fn kept(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::ProcessDetect(_)
            | EventKind::ReportedDetect { .. }
            | EventKind::ProcessDeath(_)
            | EventKind::ReportedEnd { .. }
            | EventKind::ProcessSuspend { .. }
            | EventKind::SessionStart { .. }
            | EventKind::Hook(_)
            | EventKind::AttentionAnswered(_)
            | EventKind::Tick
            | EventKind::ChildObserved(_)
            | EventKind::ToolWaitObserved(_)
            | EventKind::WorkflowObserved { .. }
            | EventKind::WorkerObserved { .. }
            | EventKind::SessionSnapshot(_)
            | EventKind::TaskStarted(_)
            | EventKind::TaskEnded { .. }
            | EventKind::TaskSnapshot { .. }
            | EventKind::ProcessTreeObserved(_)
    )
}

pub fn apply(board: &mut Switchboard, event: Event, entries: &mut Vec<Entry>) -> bool {
    if let EventKind::BlockSighting(title) = &event.kind {
        let answers = board.sighting_answers(title, event.at);
        let mut changed = false;
        for answer in answers {
            changed |= apply(board, answer, entries);
        }
        return changed;
    }
    if !kept(&event.kind) {
        return board.apply(event);
    }
    let held = match &event.kind {
        EventKind::SessionStart { session, .. } => Some(session),
        EventKind::Hook(h) => Some(&h.session),
        EventKind::SessionSnapshot(s) => Some(&s.session),
        _ => None,
    }
    .and_then(|session| {
        board
            .holder(session)
            .map(|victim| (victim, session.clone()))
    });
    let at = event.at;
    entries.push((board.owner(&event), event.clone()));
    let changed = board.apply(event);
    // A takeover is filed under the agent that lost the session too, so its replay sees it.
    if let Some((victim, session)) = held
        && let Some(taker) = board.holder(&session).filter(|taker| *taker != victim)
    {
        entries.push((
            Some(victim),
            Event {
                at,
                kind: EventKind::SessionStart {
                    key: taker,
                    session,
                },
            },
        ));
    }
    changed
}

#[cfg(feature = "history")]
pub fn key_blob(key: AgentKey) -> Vec<u8> {
    key.to_bytes().to_vec()
}

#[cfg(feature = "history")]
pub fn write(conn: &mut Connection, entries: &[Entry]) -> rusqlite::Result<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    {
        let mut insert =
            tx.prepare_cached("INSERT INTO events (at, kind, key, bytes) VALUES (?1, ?2, ?3, ?4)")?;
        let mut live = tx.prepare_cached(
            "INSERT OR IGNORE INTO live (key, since) VALUES (?1, last_insert_rowid())",
        )?;
        let mut dead = tx.prepare_cached("DELETE FROM live WHERE key = ?1")?;
        let mut took = tx.prepare_cached(
            "INSERT OR IGNORE INTO takeovers (victim, taker, since)
                SELECT ?1, key, since FROM live WHERE key = ?2",
        )?;
        let mut released = tx.prepare_cached("DELETE FROM takeovers WHERE victim = ?1")?;
        for (key, event) in entries {
            if let (Some(victim), EventKind::SessionStart { key: taker, .. }) = (key, &event.kind)
                && victim != taker
            {
                took.execute(params![key_blob(*victim), key_blob(*taker)])?;
                continue;
            }
            let bytes = match wire::encode(event) {
                Ok(bytes) => bytes,
                Err(error) => {
                    eprintln!("switchboard: event not journaled: {error}");
                    continue;
                }
            };
            let key = key.map(key_blob);
            insert.execute(params![event.at, bytes[1], key, bytes])?;
            match &event.kind {
                EventKind::ProcessDetect(p) => {
                    live.execute(params![key_blob(AgentKey::Process(p.process_key()))])?;
                }
                EventKind::ReportedDetect { serial, .. } => {
                    live.execute(params![key_blob(AgentKey::Reported { serial: *serial })])?;
                }
                EventKind::ProcessDeath(k) => {
                    dead.execute(params![key_blob(AgentKey::Process(*k))])?;
                    released.execute(params![key_blob(AgentKey::Process(*k))])?;
                }
                EventKind::ReportedEnd { serial } => {
                    let key = key_blob(AgentKey::Reported { serial: *serial });
                    dead.execute(params![key])?;
                    released.execute(params![key])?;
                }
                _ => {}
            }
        }
    }
    tx.commit()
}

#[cfg(feature = "history")]
pub fn read_live(conn: &Connection) -> rusqlite::Result<Vec<Event>> {
    let live: Vec<(Vec<u8>, i64)> = conn
        .prepare_cached(
            "SELECT key, min(since) FROM (
                SELECT key, since FROM live
                UNION ALL SELECT taker, since FROM takeovers
            ) GROUP BY key",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let Some(first) = live.iter().map(|(_, since)| *since).min() else {
        return Ok(Vec::new());
    };
    let row = |row: &rusqlite::Row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?));
    let mut rows = Vec::new();
    let mut select =
        conn.prepare_cached("SELECT seq, bytes FROM events WHERE key = ?1 AND seq >= ?2")?;
    for (key, since) in &live {
        for found in select.query_map(params![key, since], row)? {
            rows.push(found?);
        }
    }
    let ticks = conn
        .prepare_cached(
            "SELECT seq, bytes FROM events WHERE key IS NULL AND seq >= ?1 AND kind = ?2",
        )?
        .query_map(params![first, TICK_KIND], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.extend(ticks);
    let unresolved = conn
        .prepare_cached("SELECT seq, bytes FROM events WHERE key IS NULL AND kind = 3 AND seq >= ?1 ORDER BY seq DESC LIMIT 4096")?
        .query_map(params![first], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.extend(unresolved);
    rows.sort_unstable_by_key(|(seq, _)| *seq);
    let mut events: Vec<Event> = Vec::with_capacity(rows.len());
    for (seq, bytes) in rows {
        let event = match wire::decode(&bytes) {
            Ok(event) => event,
            Err(error) => {
                eprintln!("switchboard: journal row {seq} skipped: {error}");
                continue;
            }
        };
        // Back-to-back ticks expire and settle the same as the last one alone.
        if matches!(event.kind, EventKind::Tick)
            && events
                .last()
                .is_some_and(|e| matches!(e.kind, EventKind::Tick))
        {
            events.pop();
        }
        events.push(event);
    }
    Ok(events)
}

pub fn replay(events: Vec<Event>) -> Switchboard {
    replay_with(events, Default::default())
}

pub fn replay_with(events: Vec<Event>, classifier: crate::model::tasks::Classifier) -> Switchboard {
    let mut board = Switchboard::with_classifier(classifier);
    board.defer_projection(true);
    for event in events {
        board.apply(event);
    }
    board.defer_projection(false);
    board.take_closed();
    board.take_settled();
    board
}

#[cfg(feature = "history")]
pub fn retain(conn: &Connection, now: i64) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM events WHERE (
                key IS NULL AND at < ?1
                OR key IS NOT NULL AND at < ?4
                    AND key NOT IN (SELECT key FROM live)
                    AND key NOT IN (SELECT taker FROM takeovers))
            AND NOT (key IS NULL AND kind = ?2
                AND seq >= (SELECT coalesce(min(since), ?3) FROM (
                    SELECT since FROM live UNION ALL SELECT since FROM takeovers)))",
        params![
            now.saturating_sub(RETAIN_MS),
            TICK_KIND,
            i64::MAX,
            now.saturating_sub(DEAD_RETAIN_MS)
        ],
    )
}
