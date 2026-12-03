//! Operator rows on disk: written, read and rebuilt from the raw edges.

use super::sqlite::{focus_from, key_from};
use crate::{
    federation::RemoteKey,
    model::{
        agents::AgentKey,
        operator::{
            Ctx, Known, Operator, OperatorInput, OperatorRow, OperatorRules, RULES, Reason, Who,
        },
    },
};
use rusqlite::{Connection, Transaction, params};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

const DAY_MS: i64 = 86_400_000;
const READER_LOOKBACK_MS: i64 = DAY_MS;
const WORKING: u8 = 1;
const DELEGATING: u8 = 4;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub days: usize,
    pub rows: usize,
}

pub fn who_text(who: &Who) -> String {
    match who {
        Who::Local(key) => {
            let (pid, starttime, boot) = key.parts();
            format!("l:{pid}:{starttime}:{boot:032x}")
        }
        Who::Remote(key) => format!("r:{}", key.selector()),
    }
}

pub fn who_parse(text: &str) -> Option<Who> {
    if let Some(rest) = text.strip_prefix("r:") {
        return RemoteKey::from_selector(rest).map(Who::Remote);
    }
    let mut parts = text.strip_prefix("l:")?.splitn(3, ':');
    let pid = parts.next()?.parse().ok()?;
    let starttime = parts.next()?.parse().ok()?;
    let boot = u128::from_str_radix(parts.next()?, 16).ok()?;
    Some(Who::Local(AgentKey::from_parts(pid, starttime, boot)))
}

pub fn ctx_text(ctx: &Ctx) -> String {
    match ctx {
        Ctx::Session(who) => format!("s:{}", who_text(who)),
        Ctx::Project(path) => format!("p:{}", path.to_string_lossy()),
        Ctx::Elsewhere => "e".into(),
    }
}

pub fn ctx_parse(text: &str) -> Option<Ctx> {
    if text == "e" {
        return Some(Ctx::Elsewhere);
    }
    if let Some(who) = text.strip_prefix("s:") {
        return who_parse(who).map(Ctx::Session);
    }
    text.strip_prefix("p:")
        .map(|path| Ctx::Project(PathBuf::from(path)))
}

fn reason_code(reason: Reason) -> i64 {
    match reason {
        Reason::Session => 0,
        Reason::Project => 1,
        Reason::Resumed => 2,
    }
}

fn reason_from(code: i64) -> Reason {
    match code {
        1 => Reason::Project,
        2 => Reason::Resumed,
        _ => Reason::Session,
    }
}

pub fn write(conn: &mut Connection, rows: &[OperatorRow], rules: u32) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    write_in(&tx, rows, rules)?;
    tx.commit()
}

pub(super) fn write_in(tx: &Transaction, rows: &[OperatorRow], rules: u32) -> rusqlite::Result<()> {
    for row in rows {
        match row {
            OperatorRow::Context { start, end, ctx } => tx
                .prepare_cached("INSERT OR IGNORE INTO operator_contexts (start, end, ctx, rules) VALUES (?1, ?2, ?3, ?4)")?
                .execute(params![start, end, ctx_text(ctx), rules])?,
            OperatorRow::Switch { at, from, to, reason } => tx
                .prepare_cached("INSERT OR IGNORE INTO operator_switches (at, from_ctx, to_ctx, reason, rules) VALUES (?1, ?2, ?3, ?4, ?5)")?
                .execute(params![at, ctx_text(from), ctx_text(to), reason_code(*reason), rules])?,
            OperatorRow::Recovery { start, end } => tx
                .prepare_cached("INSERT OR IGNORE INTO operator_recovery (start, end, rules) VALUES (?1, ?2, ?3)")?
                .execute(params![start, end, rules])?,
            OperatorRow::Away { start, end } => tx
                .prepare_cached("INSERT OR IGNORE INTO operator_away (start, end, rules) VALUES (?1, ?2, ?3)")?
                .execute(params![start, end, rules])?,
        };
    }
    Ok(())
}

// Each table's spans never overlap, so only the last row before the window can straddle its start.
fn spans(
    conn: &Connection,
    table: &str,
    ctx: bool,
    start: i64,
    end: i64,
) -> rusqlite::Result<Vec<(i64, i64, String)>> {
    let column = if ctx { "ctx" } else { "''" };
    let row = |row: &rusqlite::Row| Ok((row.get(0)?, row.get(1)?, row.get(2)?));
    let mut found: Vec<(i64, i64, String)> = conn
        .prepare_cached(&format!(
            "SELECT start, end, {column} FROM {table} WHERE start < ?1 ORDER BY start DESC LIMIT 1"
        ))?
        .query_map(params![start], row)?
        .collect::<rusqlite::Result<_>>()?;
    found.retain(|span| span.1 > start);
    let inside = conn
        .prepare_cached(&format!("SELECT start, end, {column} FROM {table} WHERE start >= ?1 AND start < ?2 ORDER BY start, end"))?
        .query_map(params![start, end], row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    found.extend(inside);
    Ok(found)
}

pub fn read(conn: &Connection, start: i64, end: i64) -> rusqlite::Result<Vec<OperatorRow>> {
    let mut out = Vec::new();
    for (start, end, ctx) in spans(conn, "operator_contexts", true, start, end)? {
        if let Some(ctx) = ctx_parse(&ctx) {
            out.push(OperatorRow::Context { start, end, ctx });
        }
    }
    let switches = conn
        .prepare_cached("SELECT at, from_ctx, to_ctx, reason FROM operator_switches WHERE at >= ?1 AND at < ?2 ORDER BY at, rowid")?
        .query_map(params![start, end], |row| {
            Ok((row.get(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (at, from, to, reason) in switches {
        if let (Some(from), Some(to)) = (ctx_parse(&from), ctx_parse(&to)) {
            out.push(OperatorRow::Switch {
                at,
                from,
                to,
                reason: reason_from(reason),
            });
        }
    }
    for (start, end, _) in spans(conn, "operator_recovery", false, start, end)? {
        out.push(OperatorRow::Recovery { start, end });
    }
    for (start, end, _) in spans(conn, "operator_away", false, start, end)? {
        out.push(OperatorRow::Away { start, end });
    }
    Ok(out)
}

struct Agent {
    known: Known,
    from: i64,
    until: Option<i64>,
}

fn agents(conn: &Connection, from: i64, now: i64) -> rusqlite::Result<Vec<Agent>> {
    conn.prepare_cached(
        "SELECT pid, starttime, boot, session, cwd, observed_at, ended_at FROM harness_processes
        WHERE observed_at <= ?2 AND (ended_at IS NULL OR ended_at >= ?1)",
    )?
    .query_map(params![from, now], |row| {
        Ok(Agent {
            known: Known {
                who: Who::Local(key_from(row.get(0)?, row.get(1)?, row.get(2)?)),
                session: row.get(3)?,
                project: row.get::<_, Option<String>>(4)?.map(PathBuf::from),
            },
            from: row.get(5)?,
            until: row.get(6)?,
        })
    })?
    .collect()
}

fn window_input(pid: i32, project: String) -> OperatorInput {
    OperatorInput::Window {
        pid,
        project: (!project.is_empty()).then(|| PathBuf::from(project)),
    }
}

fn seeds(conn: &Connection, from: i64) -> rusqlite::Result<Vec<OperatorInput>> {
    let mut found: Vec<(i64, OperatorInput)> = Vec::new();
    let focus = conn
        .prepare_cached("SELECT at, target, pid, starttime, boot, host, remote_boot FROM focus_edges WHERE at < ?1 ORDER BY at DESC, rowid DESC LIMIT 1")?
        .query_map(params![from], focus_from)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    found.extend(
        focus
            .into_iter()
            .map(|(at, focus)| (at, OperatorInput::AgentFocus(focus))),
    );
    let window = conn
        .prepare_cached("SELECT at, pid, project FROM window_edges WHERE at < ?1 ORDER BY at DESC, rowid DESC LIMIT 1")?
        .query_map(params![from], |row| Ok((row.get(0)?, window_input(row.get(1)?, row.get(2)?))))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    found.extend(window);
    let readers = conn
        .prepare_cached(
            "SELECT at, pid, session FROM reader_edges r WHERE attached = 1 AND at < ?1 AND at >= ?2
            AND NOT EXISTS (SELECT 1 FROM reader_edges d WHERE d.pid = r.pid AND d.at < ?1
                AND (d.at > r.at OR (d.at = r.at AND d.rowid > r.rowid)))",
        )?
        .query_map(params![from, from - READER_LOOKBACK_MS], |row| {
            let session: String = row.get(2)?;
            Ok((row.get(0)?, OperatorInput::ReaderAttach { pid: row.get(1)?, session: (!session.is_empty()).then_some(session) }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    found.extend(readers);
    found.sort_by_key(|(at, _)| *at);
    Ok(found.into_iter().map(|(_, input)| input).collect())
}

// Runs are the stored spans; a submit is the start of a working span after one that was not running.
fn submits(conn: &Connection, from: i64, now: i64) -> rusqlite::Result<Vec<(i64, Who)>> {
    let rows = conn
        .prepare_cached(
            "SELECT pid, starttime, boot, start, status FROM runs WHERE end >= ?1 AND start <= ?2
            ORDER BY pid, starttime, boot, start",
        )?
        .query_map(params![from, now], |row| {
            Ok((
                key_from(row.get(0)?, row.get(1)?, row.get(2)?),
                row.get::<_, i64>(3)?,
                row.get::<_, u8>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    let mut before: Option<(AgentKey, u8)> = None;
    for (key, start, status) in rows {
        let previous = before
            .filter(|(last, _)| *last == key)
            .map(|(_, status)| status);
        before = Some((key, status));
        let running = previous.is_some_and(|status| status == WORKING || status == DELEGATING);
        if status == WORKING && !running && start >= from {
            out.push((start, Who::Local(key)));
        }
    }
    Ok(out)
}

pub fn replay(
    conn: &Connection,
    from: i64,
    now: i64,
    settings: OperatorRules,
) -> rusqlite::Result<Vec<OperatorRow>> {
    let mut events: Vec<(i64, u8, OperatorInput)> = Vec::new();
    let mut edges = conn.prepare_cached("SELECT at, target, pid, starttime, boot, host, remote_boot FROM focus_edges WHERE at >= ?1 AND at <= ?2 ORDER BY at, rowid")?;
    for edge in edges.query_map(params![from, now], focus_from)? {
        let (at, focus) = edge?;
        events.push((at, 0, OperatorInput::AgentFocus(focus)));
    }
    let mut edges = conn.prepare_cached(
        "SELECT at, pid, project FROM window_edges WHERE at >= ?1 AND at <= ?2 ORDER BY at, rowid",
    )?;
    for edge in edges.query_map(params![from, now], |row| {
        Ok((row.get(0)?, window_input(row.get(1)?, row.get(2)?)))
    })? {
        let (at, input) = edge?;
        events.push((at, 1, input));
    }
    let mut edges = conn.prepare_cached("SELECT at, attached, pid, session FROM reader_edges WHERE at >= ?1 AND at <= ?2 ORDER BY at, rowid")?;
    let readers = edges.query_map(params![from, now], |row| {
        let (at, attached, pid, session): (i64, bool, i32, String) =
            (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        let input = if attached {
            OperatorInput::ReaderAttach {
                pid,
                session: (!session.is_empty()).then_some(session),
            }
        } else {
            OperatorInput::ReaderDetach { pid }
        };
        Ok((at, input))
    })?;
    for edge in readers {
        let (at, input) = edge?;
        events.push((at, 2, input));
    }
    let mut edges = conn.prepare_cached(
        "SELECT at, active FROM input_edges WHERE at >= ?1 AND at <= ?2 ORDER BY at, rowid",
    )?;
    for edge in edges.query_map(params![from, now], |row| {
        Ok((
            row.get(0)?,
            OperatorInput::Input {
                active: row.get(1)?,
            },
        ))
    })? {
        let (at, input) = edge?;
        events.push((at, 3, input));
    }
    for (at, who) in submits(conn, from, now)? {
        events.push((at, 4, OperatorInput::Submit(who)));
    }
    let seeded: Vec<_> = seeds(conn, from)?
        .into_iter()
        .map(|input| (from, 0, input))
        .collect();
    events.splice(0..0, seeded);
    events.sort_by_key(|(at, order, _)| (*at, *order));
    let agents = agents(conn, from, now)?;
    let mut operator = Operator::new(settings);
    let mut out = Vec::new();
    let mut alive: Option<Vec<usize>> = None;
    for (at, _, input) in events {
        if !matches!(input, OperatorInput::Input { .. }) {
            let now_alive: Vec<usize> = (0..agents.len())
                .filter(|&i| agents[i].from <= at && agents[i].until.is_none_or(|until| until > at))
                .collect();
            if alive.as_ref() != Some(&now_alive) {
                let known = now_alive.iter().map(|&i| agents[i].known.clone()).collect();
                operator.step(at, OperatorInput::Directory(known), &mut out);
                alive = Some(now_alive);
            }
        }
        operator.step(at, input, &mut out);
    }
    operator.tick(now, &mut out);
    Ok(out)
}

pub fn anchor(row: &OperatorRow) -> i64 {
    match row {
        OperatorRow::Context { start, .. }
        | OperatorRow::Recovery { start, .. }
        | OperatorRow::Away { start, .. } => *start,
        OperatorRow::Switch { at, .. } => *at,
    }
}

fn days(conn: &Connection, sql: &str, args: &[i64]) -> rusqlite::Result<BTreeSet<i64>> {
    conn.prepare_cached(sql)?
        .query_map(rusqlite::params_from_iter(args), |row| row.get(0))?
        .collect()
}

pub fn rebuild(
    conn: &mut Connection,
    since: i64,
    now: i64,
    settings: OperatorRules,
) -> rusqlite::Result<Report> {
    let offset = settings.utc_offset_ms;
    let mut edge_days = BTreeSet::new();
    for (table, column) in [
        ("focus_edges", "at"),
        ("window_edges", "at"),
        ("input_edges", "at"),
        ("reader_edges", "at"),
        ("runs", "start"),
    ] {
        let sql = format!(
            "SELECT DISTINCT (?2 + {column}) / {DAY_MS} FROM {table} WHERE {column} >= ?1 AND {column} < ?3"
        );
        edge_days.extend(days(conn, &sql, &[since, offset, now])?);
    }
    let mut have = BTreeSet::new();
    let mut old = BTreeSet::new();
    for (table, column) in [
        ("operator_contexts", "start"),
        ("operator_switches", "at"),
        ("operator_recovery", "start"),
        ("operator_away", "start"),
    ] {
        let sql = format!(
            "SELECT DISTINCT (?2 + {column}) / {DAY_MS} FROM {table} WHERE {column} >= ?1 AND {column} < ?3"
        );
        have.extend(days(conn, &sql, &[since, offset, now])?);
        let sql = format!(
            "SELECT DISTINCT (?2 + {column}) / {DAY_MS} FROM {table} WHERE {column} >= ?1 AND {column} < ?3 AND rules < ?4"
        );
        old.extend(days(conn, &sql, &[since, offset, now, RULES.into()])?);
    }
    let stale: BTreeSet<i64> = old
        .into_iter()
        .chain(edge_days.difference(&have).copied())
        .collect();
    let Some(first) = stale.first().copied() else {
        return Ok(Report::default());
    };
    let day_of = |at: i64| (at + offset).div_euclid(DAY_MS);
    let from = first * DAY_MS - offset;
    let rows = replay(conn, from, now, settings)?;
    let kept: Vec<OperatorRow> = rows
        .into_iter()
        .filter(|row| anchor(row) < now && stale.contains(&day_of(anchor(row))))
        .collect();
    let tx = conn.transaction()?;
    for day in &stale {
        let (low, high) = (
            day * DAY_MS - offset,
            ((day + 1) * DAY_MS - offset).min(now),
        );
        for (table, column) in [
            ("operator_contexts", "start"),
            ("operator_switches", "at"),
            ("operator_recovery", "start"),
            ("operator_away", "start"),
        ] {
            tx.execute(
                &format!("DELETE FROM {table} WHERE {column} >= ?1 AND {column} < ?2"),
                params![low, high],
            )?;
        }
    }
    write_in(&tx, &kept, RULES)?;
    tx.commit()?;
    Ok(Report {
        days: stale.len(),
        rows: kept.len(),
    })
}

pub fn since(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT min(at) FROM (SELECT min(start) AS at FROM operator_contexts UNION ALL SELECT min(at) FROM operator_switches
        UNION ALL SELECT min(start) FROM operator_recovery UNION ALL SELECT min(start) FROM operator_away)",
        [],
        |row| row.get(0),
    )
}

pub fn first_edge(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT min(at) FROM (SELECT min(at) AS at FROM focus_edges UNION ALL SELECT min(at) FROM window_edges
        UNION ALL SELECT min(at) FROM input_edges UNION ALL SELECT min(at) FROM reader_edges)",
        [],
        |row| row.get(0),
    )
}

// Live rows start at or after the daemon's start, so rebuilding only before it cannot meet them.
pub fn rebuild_before_start(
    path: &Path,
    started: i64,
    settings: OperatorRules,
) -> rusqlite::Result<Option<Report>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(10))?;
    let Some(since) = first_edge(&conn)? else {
        return Ok(None);
    };
    rebuild(&mut conn, since, started, settings).map(Some)
}
