//! SQLite schema, migrations, etc.

use super::edges::{Edge, EdgeLog};
#[cfg(feature = "attention")]
use crate::model::operator::OperatorRow;
use crate::{
    children::Closed,
    journal,
    model::agents::AgentKey,
    model::events::{ChildKind, Event, Focus, ToolCall, Usage},
    settled::{AgentRow, BindingChange, ClosedAttention, RunRow, SessionRow, Settled},
    stored::Stored,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub enum Message {
    Closed(Vec<Closed>),
    Usage { at: i64, usage: Usage },
    ToolCall(ToolCall),
    Settled(Settled),
    Journal(Vec<journal::Entry>),
}

#[derive(Clone)]
pub(super) struct Flushed {
    activity: Arc<AtomicI64>,
    focus: Arc<AtomicI64>,
}

impl Default for Flushed {
    fn default() -> Self {
        Self {
            activity: Arc::new(AtomicI64::new(i64::MIN)),
            focus: Arc::new(AtomicI64::new(i64::MIN)),
        }
    }
}

impl Flushed {
    pub(super) fn activity_at(&self) -> i64 {
        self.activity.load(Ordering::Acquire)
    }

    pub(super) fn focus_at(&self) -> i64 {
        self.focus.load(Ordering::Acquire)
    }
}

const RETRY_CAP: Duration = Duration::from_secs(60);
const ZONE_CHECK: Duration = Duration::from_secs(60);
const RETENTION_CHECK: Duration = Duration::from_secs(60 * 60);
const BATCH: Duration = Duration::from_secs(1);

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS subagents (
            session TEXT NOT NULL,
            id TEXT NOT NULL,
            type TEXT NOT NULL,
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            suspect INTEGER NOT NULL DEFAULT 0,
            legacy INTEGER NOT NULL DEFAULT 0,
            kind TEXT NOT NULL DEFAULT 'plain',
            PRIMARY KEY (session, id, start)
        );
        CREATE INDEX IF NOT EXISTS subagents_start ON subagents (start);
        CREATE INDEX IF NOT EXISTS subagents_end ON subagents (end);
        CREATE TABLE IF NOT EXISTS tool_waits (
            session TEXT NOT NULL,
            writer TEXT NOT NULL,
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            PRIMARY KEY (session, writer, start)
        );
        CREATE INDEX IF NOT EXISTS tool_waits_start ON tool_waits (start);
        CREATE INDEX IF NOT EXISTS tool_waits_end ON tool_waits (end);
        CREATE TABLE IF NOT EXISTS tool_calls (
            session TEXT NOT NULL,
            writer TEXT NOT NULL,
            id TEXT NOT NULL,
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            command TEXT NOT NULL,
            description TEXT NOT NULL,
            category TEXT NOT NULL,
            PRIMARY KEY (session, writer, id)
        );
        CREATE INDEX IF NOT EXISTS tool_calls_start ON tool_calls (start);
        CREATE INDEX IF NOT EXISTS tool_calls_end ON tool_calls (end);
        CREATE INDEX IF NOT EXISTS tool_calls_category ON tool_calls (category);
        CREATE TABLE IF NOT EXISTS workflows (
            session TEXT NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL,
            start INTEGER NOT NULL, last_activity INTEGER NOT NULL, end INTEGER, status TEXT NOT NULL,
            updated_at INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY (session, id)
        );
        CREATE TABLE IF NOT EXISTS workflow_workers (
            session TEXT NOT NULL, id TEXT NOT NULL, workflow TEXT NOT NULL,
            description TEXT NOT NULL, phase TEXT NOT NULL, PRIMARY KEY (session, id)
        );
        CREATE TABLE IF NOT EXISTS tz_changes (
            at INTEGER NOT NULL,
            offset_seconds INTEGER NOT NULL,
            name TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS usage (
            session TEXT NOT NULL,
            message TEXT NOT NULL,
            event_at INTEGER NOT NULL,
            at INTEGER NOT NULL,
            pid INTEGER NOT NULL,
            starttime INTEGER NOT NULL,
            boot BLOB NOT NULL,
            model TEXT NOT NULL,
            input INTEGER NOT NULL,
            output INTEGER NOT NULL,
            cache_read INTEGER NOT NULL,
            cache_create INTEGER NOT NULL,
            cost_micros INTEGER,
            provider TEXT,
            PRIMARY KEY (session, message)
        );
        CREATE INDEX IF NOT EXISTS usage_at ON usage (at);
        CREATE TABLE IF NOT EXISTS plan_samples (
            provider TEXT NOT NULL,
            limit_key TEXT NOT NULL,
            at INTEGER NOT NULL,
            label TEXT NOT NULL,
            model TEXT,
            percent REAL NOT NULL,
            resets_at INTEGER,
            PRIMARY KEY (provider, limit_key, at)
        );
        CREATE INDEX IF NOT EXISTS plan_samples_at ON plan_samples (at);
        CREATE TABLE IF NOT EXISTS harness_processes (
            pid INTEGER NOT NULL,
            starttime INTEGER NOT NULL,
            boot BLOB NOT NULL,
            harness TEXT NOT NULL,
            cwd TEXT,
            project TEXT NOT NULL,
            title TEXT NOT NULL,
            session TEXT,
            parent_pid INTEGER,
            parent_starttime INTEGER,
            parent_boot BLOB,
            observed_at INTEGER NOT NULL,
            ended_at INTEGER,
            PRIMARY KEY (pid, starttime, boot)
        );
        CREATE INDEX IF NOT EXISTS harness_processes_session ON harness_processes (session);
        CREATE INDEX IF NOT EXISTS harness_processes_observed_at ON harness_processes (observed_at);
        CREATE TABLE IF NOT EXISTS harness_sessions (
            session TEXT PRIMARY KEY,
            harness TEXT NOT NULL,
            provider TEXT,
            model TEXT,
            parent_session TEXT,
            parent_kind TEXT,
            project TEXT NOT NULL,
            title TEXT NOT NULL,
            first_seen INTEGER NOT NULL,
            last_seen INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS harness_sessions_last_seen ON harness_sessions (last_seen);
        CREATE TABLE IF NOT EXISTS bindings (
            session TEXT NOT NULL,
            pid INTEGER NOT NULL,
            starttime INTEGER NOT NULL,
            boot BLOB NOT NULL,
            start INTEGER NOT NULL,
            end INTEGER,
            source TEXT NOT NULL,
            PRIMARY KEY (session, pid, starttime, boot, start)
        );
        CREATE INDEX IF NOT EXISTS bindings_process ON bindings (pid, starttime, boot, start);
        CREATE TABLE IF NOT EXISTS runs (
            pid INTEGER NOT NULL,
            starttime INTEGER NOT NULL,
            boot BLOB NOT NULL,
            session TEXT NOT NULL,
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            status INTEGER NOT NULL,
            PRIMARY KEY (pid, starttime, boot, session, start)
        );
        CREATE INDEX IF NOT EXISTS runs_session ON runs (session);
        CREATE INDEX IF NOT EXISTS runs_start ON runs (start);
        CREATE INDEX IF NOT EXISTS runs_end ON runs (end);
        CREATE TABLE IF NOT EXISTS child_attention (
            session TEXT NOT NULL,
            id TEXT NOT NULL,
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            user_input INTEGER NOT NULL,
            placeholder INTEGER NOT NULL,
            PRIMARY KEY (session, id, start)
        );
        CREATE INDEX IF NOT EXISTS child_attention_start ON child_attention (start);
        CREATE INDEX IF NOT EXISTS child_attention_end ON child_attention (end);
        CREATE TABLE IF NOT EXISTS activity_edges (
            at INTEGER NOT NULL,
            active INTEGER NOT NULL,
            UNIQUE (at, active)
        );
        CREATE TABLE IF NOT EXISTS focus_edges (
            at INTEGER NOT NULL,
            target INTEGER NOT NULL,
            pid INTEGER NOT NULL DEFAULT 0,
            starttime INTEGER NOT NULL DEFAULT 0,
            boot BLOB NOT NULL DEFAULT x'',
            host TEXT NOT NULL DEFAULT '',
            remote_boot TEXT NOT NULL DEFAULT '',
            UNIQUE (at, target, pid, starttime, boot, host, remote_boot)
        );
        CREATE INDEX IF NOT EXISTS focus_edges_at ON focus_edges (at);
        CREATE TABLE IF NOT EXISTS events (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            at INTEGER NOT NULL,
            kind INTEGER NOT NULL,
            key BLOB,
            bytes BLOB NOT NULL
        );
        CREATE INDEX IF NOT EXISTS events_key ON events (key, seq);
        CREATE INDEX IF NOT EXISTS events_at ON events (at);
        CREATE TABLE IF NOT EXISTS live (
            key BLOB PRIMARY KEY,
            since INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS takeovers (
            victim BLOB NOT NULL,
            taker BLOB NOT NULL,
            since INTEGER NOT NULL,
            PRIMARY KEY (victim, taker)
        );",
    )?;
    #[cfg(feature = "attention")]
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS window_edges (
            at INTEGER NOT NULL,
            app TEXT NOT NULL,
            pid INTEGER NOT NULL,
            project TEXT NOT NULL DEFAULT '',
            UNIQUE (at, app, pid, project)
        );
        CREATE INDEX IF NOT EXISTS window_edges_at ON window_edges (at);
        CREATE TABLE IF NOT EXISTS input_edges (
            at INTEGER NOT NULL,
            active INTEGER NOT NULL,
            UNIQUE (at, active)
        );
        CREATE INDEX IF NOT EXISTS input_edges_at ON input_edges (at);
        CREATE TABLE IF NOT EXISTS reader_edges (
            at INTEGER NOT NULL,
            attached INTEGER NOT NULL,
            pid INTEGER NOT NULL,
            starttime INTEGER NOT NULL DEFAULT 0,
            agent TEXT NOT NULL DEFAULT '',
            session TEXT NOT NULL DEFAULT '',
            \"window\" INTEGER NOT NULL DEFAULT 0,
            resource TEXT NOT NULL DEFAULT '',
            title TEXT NOT NULL DEFAULT '',
            UNIQUE (at, attached, pid, starttime, agent, session, \"window\", resource)
        );
        CREATE INDEX IF NOT EXISTS reader_edges_at ON reader_edges (at);
        CREATE TABLE IF NOT EXISTS operator_contexts (
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            ctx TEXT NOT NULL,
            rules INTEGER NOT NULL,
            UNIQUE (start, end, ctx)
        );
        CREATE INDEX IF NOT EXISTS operator_contexts_start ON operator_contexts (start);
        CREATE TABLE IF NOT EXISTS operator_switches (
            at INTEGER NOT NULL,
            from_ctx TEXT NOT NULL,
            to_ctx TEXT NOT NULL,
            reason INTEGER NOT NULL,
            rules INTEGER NOT NULL,
            UNIQUE (at, from_ctx, to_ctx, reason)
        );
        CREATE INDEX IF NOT EXISTS operator_switches_at ON operator_switches (at);
        CREATE TABLE IF NOT EXISTS operator_recovery (
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            rules INTEGER NOT NULL,
            UNIQUE (start, end)
        );
        CREATE INDEX IF NOT EXISTS operator_recovery_start ON operator_recovery (start);
        CREATE TABLE IF NOT EXISTS operator_away (
            start INTEGER NOT NULL,
            end INTEGER NOT NULL,
            rules INTEGER NOT NULL,
            UNIQUE (start, end)
        );
        CREATE INDEX IF NOT EXISTS operator_away_start ON operator_away (start);",
    )?;
    #[cfg(feature = "attention")]
    for (column, kind) in [
        ("window", "INTEGER NOT NULL DEFAULT 0"),
        ("resource", "TEXT NOT NULL DEFAULT ''"),
        ("title", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if !has_column(&conn, "reader_edges", column)? {
            conn.execute_batch(&format!(
                "ALTER TABLE reader_edges ADD COLUMN \"{column}\" {kind}"
            ))?;
        }
    }
    migrate(&conn)?;
    Ok(conn)
}

pub const SCHEMA_VERSION: i64 = 12;

// Rows stored before the kind column name workflow runs only by their id.
const LEGACY_WORKFLOW: &str = "id GLOB 'wf_*'";

fn has_suspect_column(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*) FROM pragma_table_info(?1) WHERE name = 'suspect'",
        [table],
        |row| row.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

fn has_table(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |row| row.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

fn has_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT count(*) FROM pragma_table_info(?1) WHERE name = ?2",
        [table, column],
        |row| row.get::<_, i64>(0),
    )
    .map(|n| n > 0)
}

// Readers of a file the daemon has not migrated yet fall back to the old names.
fn subagent_table(conn: &Connection) -> rusqlite::Result<(&'static str, &'static str)> {
    Ok(if has_table(conn, "subagents")? {
        ("subagents", "type")
    } else {
        ("children", "label")
    })
}

fn process_table(conn: &Connection) -> rusqlite::Result<&'static str> {
    Ok(if has_table(conn, "harness_processes")? {
        "harness_processes"
    } else {
        "agents"
    })
}

fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match migrate_in_transaction(conn) {
        Ok(()) => conn.execute_batch("COMMIT"),
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(error)
        }
    }
}

fn migrate_in_transaction(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version >= SCHEMA_VERSION {
        return Ok(());
    }
    if !has_column(conn, "workflows", "updated_at")? {
        conn.execute_batch(
            "ALTER TABLE workflows ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0",
        )?;
    }
    if has_table(conn, "children")? {
        if !has_suspect_column(conn, "children")? {
            conn.execute_batch(
                "ALTER TABLE children ADD COLUMN suspect INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        if version < 10 {
            conn.execute_batch(
                "INSERT OR IGNORE INTO workflows (session,id,name,start,last_activity,end,status)
                SELECT session,id,label,start,end,end,'unknown' FROM children WHERE id GLOB 'wf_*'",
            )?;
        }
        if version < 9 {
            // Spans stored before bursts merged a resumed subagent across its idle gaps.
            conn.execute_batch(
                "CREATE TABLE children_v9 (
                    session TEXT NOT NULL,
                    id TEXT NOT NULL,
                    label TEXT NOT NULL,
                    start INTEGER NOT NULL,
                    end INTEGER NOT NULL,
                    suspect INTEGER NOT NULL DEFAULT 0,
                    legacy INTEGER NOT NULL DEFAULT 0,
                    PRIMARY KEY (session, id, start)
                );
                INSERT OR IGNORE INTO children_v9 (session, id, label, start, end, suspect, legacy)
                    SELECT session, id, label, start, end, suspect,
                        id NOT GLOB 'wf_*' AND NOT EXISTS (
                            SELECT 1 FROM workflow_workers w WHERE w.session = children.session AND w.id = children.id)
                    FROM children;
                DROP TABLE children;
                ALTER TABLE children_v9 RENAME TO children;",
            )?;
        }
        conn.execute_batch(
            "INSERT OR IGNORE INTO subagents (session, id, type, start, end, suspect, legacy)
                SELECT session, id, label, start, end, suspect, legacy FROM children;
            DROP TABLE children;",
        )?;
    }
    if !has_column(conn, "subagents", "kind")? {
        conn.execute_batch("ALTER TABLE subagents ADD COLUMN kind TEXT NOT NULL DEFAULT 'plain'")?;
    }
    if version < 12 {
        conn.execute_batch(&format!(
            "UPDATE subagents SET kind = 'workflow' WHERE {LEGACY_WORKFLOW}"
        ))?;
    }
    if has_table(conn, "agents")? {
        conn.execute_batch(
            "INSERT OR IGNORE INTO harness_processes
                    (pid, starttime, boot, harness, project, title, session, observed_at, ended_at)
                SELECT pid, starttime, boot, harness, project, title, session, observed_at, ended_at FROM agents;
            DROP TABLE agents;",
        )?;
    }
    if !has_column(conn, "usage", "provider")? {
        conn.execute_batch("ALTER TABLE usage ADD COLUMN provider TEXT")?;
    }
    backfill_sessions(conn)?;
    conn.pragma_update(None, "user_version", SCHEMA_VERSION)
}

// Reported agents carry this boot in their key and hold no process.
const REPORTED_BOOT_BLOB: &str = "x'ffffffffffffffffffffffffffffffff'";

fn backfill_sessions(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(&format!(
        "INSERT OR IGNORE INTO harness_sessions
            (session, harness, provider, model, parent_session, parent_kind, project, title, first_seen, last_seen)
        SELECT r.session, coalesce(a.harness, ''), NULL,
            (SELECT u.model FROM usage u WHERE u.session = r.session AND u.model != ''
                ORDER BY u.event_at DESC LIMIT 1),
            NULL, NULL, coalesce(a.project, ''), coalesce(a.title, ''),
            (SELECT min(f.start) FROM runs f WHERE f.session = r.session), max(r.end)
        FROM runs r LEFT JOIN harness_processes a
            ON a.pid = r.pid AND a.starttime = r.starttime AND a.boot = r.boot
        WHERE r.session != ''
        GROUP BY r.session;
        INSERT OR IGNORE INTO bindings (session, pid, starttime, boot, start, end, source)
        SELECT s.session, s.pid, s.starttime, s.boot, min(s.start),
            CASE WHEN p.ended_at IS NULL AND s.stretch = s.last_stretch THEN NULL ELSE max(s.end) END,
            'backfill'
        FROM (
            SELECT pid, starttime, boot, session, start, end,
                sum(new_stretch) OVER (PARTITION BY pid, starttime, boot
                    ORDER BY start, end, session ROWS UNBOUNDED PRECEDING) AS stretch,
                sum(new_stretch) OVER (PARTITION BY pid, starttime, boot) AS last_stretch
            FROM (
                SELECT pid, starttime, boot, session, start, end,
                    session IS NOT lag(session) OVER (PARTITION BY pid, starttime, boot
                        ORDER BY start, end, session) AS new_stretch
                FROM runs WHERE session != '' AND boot != {REPORTED_BOOT_BLOB}
            )
        ) s LEFT JOIN harness_processes p
            ON p.pid = s.pid AND p.starttime = s.starttime AND p.boot = s.boot
        GROUP BY s.pid, s.starttime, s.boot, s.stretch, s.session;"
    ))
}

// Start and end of a child span when a second record for it arrives.
pub fn merge_span(old: (i64, i64, bool), new: (i64, i64, bool)) -> (i64, i64, bool) {
    match (old.2, new.2) {
        (true, false) => new,
        (false, true) => old,
        (suspect, _) => (old.0.min(new.0), old.1.max(new.1), suspect),
    }
}

// Fold a span into the spans it overlaps.
pub fn fold_span(spans: &mut Vec<Closed>, incoming: Closed) {
    let mut merged = incoming;
    while let Some(i) = spans.iter().position(|old| {
        old.session == merged.session
            && old.id == merged.id
            && old.start <= merged.end
            && merged.start <= old.end
    }) {
        let old = spans.swap_remove(i);
        (merged.start, merged.end, merged.suspect) = merge_span(
            (old.start, old.end, old.suspect),
            (merged.start, merged.end, merged.suspect),
        );
        if merged.label.is_empty() {
            merged.label = old.label;
        }
    }
    spans.push(merged);
}

pub fn write(conn: &mut Connection, closed: &[Closed]) -> rusqlite::Result<()> {
    if closed.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    {
        let mut overlapping = tx.prepare_cached(
            "SELECT type, start, end, suspect, legacy FROM subagents
            WHERE session = ?1 AND id = ?2 AND start <= ?4 AND end >= ?3",
        )?;
        let mut remove = tx.prepare_cached(
            "DELETE FROM subagents WHERE session = ?1 AND id = ?2 AND start <= ?4 AND end >= ?3",
        )?;
        let mut insert = tx.prepare_cached(
            "INSERT OR REPLACE INTO subagents (session, id, type, start, end, suspect, legacy, kind)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7)",
        )?;
        let mut known = tx.prepare_cached(
            "SELECT type FROM subagents WHERE session = ?1 AND id = ?2 AND type != '' LIMIT 1",
        )?;
        for child in closed {
            let fallback: String = known
                .query_row(params![child.session, child.id], |row| row.get(0))
                .optional()?
                .unwrap_or_default();
            let mut stored = Vec::new();
            let (mut start, mut end) = (child.start, child.end);
            loop {
                let found = overlapping
                    .query_map(params![child.session, child.id, start, end], |row| {
                        Ok((
                            Closed {
                                session: child.session.clone(),
                                id: child.id.clone(),
                                label: row.get(0)?,
                                start: row.get(1)?,
                                end: row.get(2)?,
                                suspect: row.get(3)?,
                                kind: child.kind,
                            },
                            row.get::<_, bool>(4)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                remove.execute(params![child.session, child.id, start, end])?;
                if found.is_empty() {
                    break;
                }
                for (old, legacy) in found {
                    if legacy {
                        continue;
                    }
                    start = start.min(old.start);
                    end = end.max(old.end);
                    stored.push(old);
                }
            }
            let mut merged = stored;
            fold_span(&mut merged, child.clone());
            for span in merged {
                let label = [span.label, child.label.clone(), fallback.clone()]
                    .into_iter()
                    .find(|label| !label.is_empty())
                    .unwrap_or_default();
                insert.execute(params![
                    span.session,
                    span.id,
                    label,
                    span.start,
                    span.end,
                    span.suspect,
                    span.kind.as_str()
                ])?;
            }
        }
    }
    tx.commit()
}

pub fn write_waits(
    tx: &rusqlite::Transaction,
    waits: &[crate::settled::ClosedWait],
) -> rusqlite::Result<()> {
    let mut overlapping = tx.prepare_cached(
        "SELECT min(start), max(end), count(*) FROM tool_waits
        WHERE session = ?1 AND writer = ?2 AND start <= ?4 AND end >= ?3",
    )?;
    let mut remove = tx.prepare_cached(
        "DELETE FROM tool_waits WHERE session = ?1 AND writer = ?2 AND start <= ?4 AND end >= ?3",
    )?;
    let mut insert = tx.prepare_cached(
        "INSERT OR REPLACE INTO tool_waits (session, writer, start, end) VALUES (?1, ?2, ?3, ?4)",
    )?;
    for wait in waits {
        let (mut start, mut end) = (wait.start, wait.end);
        loop {
            let (low, high, count): (Option<i64>, Option<i64>, i64) = overlapping
                .query_row(params![wait.session, wait.writer, start, end], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?;
            if count == 0 {
                break;
            }
            remove.execute(params![wait.session, wait.writer, start, end])?;
            start = start.min(low.unwrap_or(start));
            end = end.max(high.unwrap_or(end));
        }
        insert.execute(params![wait.session, wait.writer, start, end])?;
    }
    Ok(())
}

fn sql_count(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub fn write_calls(conn: &mut Connection, calls: &[ToolCall]) -> rusqlite::Result<()> {
    if calls.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    {
        let mut upsert = tx.prepare_cached(
            "INSERT INTO tool_calls (session, writer, id, start, end, command, description, category)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ON CONFLICT (session, writer, id) DO UPDATE SET
                start = excluded.start, end = excluded.end, command = excluded.command,
                description = excluded.description, category = excluded.category
            WHERE excluded.end >= tool_calls.end",
        )?;
        for call in calls {
            upsert.execute(params![
                call.session,
                call.writer,
                call.id,
                call.start,
                call.end,
                call.command,
                call.description,
                call.category
            ])?;
        }
    }
    tx.commit()
}

pub fn write_usage(conn: &mut Connection, reports: &[(i64, Usage)]) -> rusqlite::Result<()> {
    if reports.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    {
        let mut upsert = tx.prepare_cached(
            "INSERT INTO usage (session, message, event_at, at, pid, starttime, boot, model,
                input, output, cache_read, cache_create, cost_micros, provider)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
            ON CONFLICT (session, message) DO UPDATE SET
                event_at = excluded.event_at, at = excluded.at, pid = excluded.pid,
                starttime = excluded.starttime, boot = excluded.boot, model = excluded.model,
                input = excluded.input, output = excluded.output,
                cache_read = excluded.cache_read, cache_create = excluded.cache_create,
                cost_micros = excluded.cost_micros, provider = excluded.provider
            WHERE usage.event_at <= excluded.event_at AND (
                usage.at IS NOT excluded.at OR usage.pid IS NOT excluded.pid
                OR usage.starttime IS NOT excluded.starttime OR usage.boot IS NOT excluded.boot
                OR usage.model IS NOT excluded.model OR usage.input IS NOT excluded.input
                OR usage.output IS NOT excluded.output
                OR usage.cache_read IS NOT excluded.cache_read
                OR usage.cache_create IS NOT excluded.cache_create
                OR usage.cost_micros IS NOT excluded.cost_micros
                OR usage.provider IS NOT excluded.provider)",
        )?;
        for (event_at, u) in reports {
            upsert.execute(params![
                u.session,
                u.message,
                event_at,
                u.at,
                u.key.parts().0,
                sql_count(u.key.parts().1),
                boot_blob(u.key),
                u.model,
                sql_count(u.tokens[0]),
                sql_count(u.tokens[1]),
                sql_count(u.tokens[2]),
                sql_count(u.tokens[3]),
                u.cost_micros.map(sql_count),
                u.provider,
            ])?;
        }
    }
    tx.commit()
}

fn boot_blob(key: AgentKey) -> Vec<u8> {
    key.parts().2.to_le_bytes().to_vec()
}

pub(super) fn key_from(pid: i32, starttime: i64, boot: Vec<u8>) -> AgentKey {
    AgentKey::from_parts(pid, starttime.max(0) as u64, boot_from(boot))
}

fn boot_from(blob: Vec<u8>) -> u128 {
    u128::from_le_bytes(blob.try_into().unwrap_or([0; 16]))
}

// The first process that ran a session, from its runs.
pub fn session_process(
    conn: &Connection,
    session: &str,
) -> rusqlite::Result<Option<crate::process::ProcessKey>> {
    conn.query_row(
        "SELECT pid, starttime, boot FROM runs WHERE session = ?1 ORDER BY start LIMIT 1",
        params![session],
        |row| {
            Ok(crate::process::ProcessKey {
                pid: row.get(0)?,
                starttime: u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                boot: boot_from(row.get(2)?),
            })
        },
    )
    .optional()
}

fn focus_columns(target: &Focus) -> (i64, i64, i64, Vec<u8>, String, String) {
    match target {
        Focus::None => (0, 0, 0, Vec::new(), String::new(), String::new()),
        Focus::Local(key) => (
            1,
            key.parts().0.into(),
            sql_count(key.parts().1),
            boot_blob(*key),
            String::new(),
            String::new(),
        ),
        Focus::Remote(key) => (
            2,
            key.pid,
            sql_count(key.starttime),
            Vec::new(),
            key.host.clone(),
            key.boot.clone(),
        ),
    }
}

pub(super) fn focus_from(row: &rusqlite::Row) -> rusqlite::Result<(i64, Focus)> {
    let at = row.get(0)?;
    let target = match row.get::<_, i64>(1)? {
        1 => Focus::Local(key_from(row.get(2)?, row.get(3)?, row.get(4)?)),
        2 => Focus::Remote(crate::federation::RemoteKey {
            pid: row.get(2)?,
            starttime: row.get::<_, i64>(3)?.max(0) as u64,
            host: row.get(5)?,
            boot: row.get(6)?,
        }),
        _ => Focus::None,
    };
    Ok((at, target))
}

pub fn write_settled(conn: &mut Connection, settled: &Settled) -> rusqlite::Result<()> {
    if settled.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    for incoming in &settled.workflows {
        let mut run = incoming.clone();
        let old = tx.query_row("SELECT session,id,name,start,last_activity,end,status,updated_at FROM workflows WHERE session=?1 AND id=?2",
            params![run.session, run.id], workflow_row).optional()?;
        if let Some(mut old) = old {
            old.merge(run);
            run = old;
        }
        tx.execute("INSERT OR REPLACE INTO workflows (session,id,name,start,last_activity,end,status,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![run.session, run.id, run.label, run.start, run.last_activity, run.end, run.status, run.updated_at])?;
    }
    for worker in &settled.workers {
        tx.execute("INSERT INTO workflow_workers (session,id,workflow,description,phase) VALUES (?1,?2,?3,?4,?5)
            ON CONFLICT (session,id) DO UPDATE SET workflow=excluded.workflow,
            description=excluded.description, phase=excluded.phase",
            params![worker.session, worker.id, worker.workflow, worker.description, worker.phase])?;
    }
    {
        let mut agent = tx.prepare_cached(
            "INSERT INTO harness_processes (pid, starttime, boot, harness, project, title, session,
                observed_at, ended_at, cwd, parent_pid, parent_starttime, parent_boot)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            ON CONFLICT (pid, starttime, boot) DO UPDATE SET
                harness = excluded.harness, project = excluded.project,
                title = excluded.title, session = excluded.session,
                observed_at = excluded.observed_at, ended_at = excluded.ended_at,
                cwd = excluded.cwd, parent_pid = excluded.parent_pid,
                parent_starttime = excluded.parent_starttime, parent_boot = excluded.parent_boot",
        )?;
        for row in &settled.agents {
            agent.execute(params![
                row.key.parts().0,
                sql_count(row.key.parts().1),
                boot_blob(row.key),
                row.harness,
                row.project,
                row.title,
                row.session,
                row.observed_at,
                row.ended_at,
                row.cwd,
                row.parent.map(|key| key.parts().0),
                row.parent.map(|key| sql_count(key.parts().1)),
                row.parent.map(boot_blob),
            ])?;
        }
        write_sessions(&tx, &settled.sessions)?;
        write_bindings(&tx, &settled.bindings)?;
        let mut revise = tx.prepare_cached(
            "DELETE FROM runs WHERE pid = ?1 AND starttime = ?2 AND boot = ?3
                AND session = ?4 AND start >= ?5",
        )?;
        for (key, session, from) in &settled.revised {
            revise.execute(params![
                key.parts().0,
                sql_count(key.parts().1),
                boot_blob(*key),
                session,
                from,
            ])?;
        }
        let mut run = tx.prepare_cached(
            "INSERT INTO runs (pid, starttime, boot, session, start, end, status)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT (pid, starttime, boot, session, start) DO UPDATE SET
                end = excluded.end, status = excluded.status",
        )?;
        for row in &settled.runs {
            run.execute(params![
                row.key.parts().0,
                sql_count(row.key.parts().1),
                boot_blob(row.key),
                row.session,
                row.start,
                row.end,
                row.status,
            ])?;
        }
        let mut attention = tx.prepare_cached(
            "INSERT INTO child_attention (session, id, start, end, user_input, placeholder)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT (session, id, start) DO UPDATE SET
                end = max(end, excluded.end), user_input = excluded.user_input,
                placeholder = excluded.placeholder",
        )?;
        for row in &settled.attention {
            attention.execute(params![
                row.session,
                row.id,
                row.start,
                row.end,
                row.user_input,
                row.placeholder,
            ])?;
        }
        write_waits(&tx, &settled.tool_waits)?;
        let mut edge =
            tx.prepare_cached("INSERT OR IGNORE INTO activity_edges (at, active) VALUES (?1, ?2)")?;
        for (at, active) in &settled.activity {
            edge.execute(params![at, active])?;
        }
        let mut focus = tx.prepare_cached(
            "INSERT OR IGNORE INTO focus_edges (at, target, pid, starttime, boot, host, remote_boot)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for (at, target) in &settled.focus {
            let (kind, pid, starttime, boot, host, remote_boot) = focus_columns(target);
            focus.execute(params![at, kind, pid, starttime, boot, host, remote_boot])?;
        }
        #[cfg(feature = "attention")]
        write_attention_edges(&tx, &settled.attention_edges)?;
        #[cfg(feature = "attention")]
        super::operator::write_in(&tx, &settled.operator, crate::model::operator::RULES)?;
    }
    tx.commit()
}

#[cfg(feature = "attention")]
fn write_attention_edges(
    tx: &rusqlite::Transaction,
    edges: &[(i64, Edge)],
) -> rusqlite::Result<()> {
    for (at, edge) in edges {
        match edge {
            Edge::Window(w) => tx
                .prepare_cached("INSERT OR IGNORE INTO window_edges (at, app, pid, project) VALUES (?1, ?2, ?3, ?4)")?
                .execute(params![at, w.app, w.pid, w.project.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()])?,
            Edge::Input(active) => tx
                .prepare_cached("INSERT OR IGNORE INTO input_edges (at, active) VALUES (?1, ?2)")?
                .execute(params![at, active])?,
            Edge::ReaderAttach { pid, starttime, window, resource, title, agent, session } => tx
                .prepare_cached("INSERT OR IGNORE INTO reader_edges (at, attached, pid, starttime, agent, session, \"window\", resource, title) VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?
                .execute(params![at, pid, sql_count(*starttime), agent.as_deref().unwrap_or(""), session.as_deref().unwrap_or(""), window, resource, title])?,
            Edge::ReaderDetach { pid } => tx
                .prepare_cached("INSERT OR IGNORE INTO reader_edges (at, attached, pid) VALUES (?1, 0, ?2)")?
                .execute(params![at, pid])?,
            Edge::Activity(_) | Edge::Focus(_) => 0,
        };
    }
    Ok(())
}

fn write_sessions(tx: &rusqlite::Transaction, sessions: &[SessionRow]) -> rusqlite::Result<()> {
    let mut upsert = tx.prepare_cached(
        "INSERT INTO harness_sessions (session, harness, provider, model, parent_session, parent_kind,
            project, title, first_seen, last_seen)
        VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)
        ON CONFLICT (session) DO UPDATE SET
            harness = excluded.harness,
            provider = coalesce(excluded.provider, provider),
            model = coalesce(excluded.model, model),
            parent_session = coalesce(parent_session, excluded.parent_session),
            parent_kind = coalesce(parent_kind, excluded.parent_kind),
            project = coalesce(nullif(excluded.project, ''), project),
            title = coalesce(nullif(excluded.title, ''), title),
            first_seen = min(first_seen, excluded.first_seen),
            last_seen = max(last_seen, excluded.last_seen)",
    )?;
    for row in sessions {
        upsert.execute(params![
            row.session,
            row.harness,
            row.provider,
            row.model,
            row.parent_session,
            row.parent_kind,
            row.project,
            row.title,
            row.seen,
        ])?;
    }
    Ok(())
}

fn write_bindings(tx: &rusqlite::Transaction, changes: &[BindingChange]) -> rusqlite::Result<()> {
    let mut open = tx.prepare_cached(
        "INSERT OR IGNORE INTO bindings (session, pid, starttime, boot, start, end, source)
        SELECT ?1, ?2, ?3, ?4, ?5, NULL, ?6
        WHERE NOT EXISTS (SELECT 1 FROM bindings
            WHERE session = ?1 AND pid = ?2 AND starttime = ?3 AND boot = ?4 AND end IS NULL)",
    )?;
    let mut close = tx.prepare_cached(
        "UPDATE bindings SET end = max(?5, start)
        WHERE session = ?1 AND pid = ?2 AND starttime = ?3 AND boot = ?4 AND end IS NULL",
    )?;
    for change in changes {
        match change {
            BindingChange::Open {
                session,
                key,
                start,
                source,
            } => {
                open.execute(params![
                    session,
                    key.parts().0,
                    sql_count(key.parts().1),
                    boot_blob(*key),
                    start,
                    source,
                ])?;
            }
            BindingChange::Close { session, key, end } => {
                close.execute(params![
                    session,
                    key.parts().0,
                    sql_count(key.parts().1),
                    boot_blob(*key),
                    end,
                ])?;
            }
        }
    }
    Ok(())
}

fn workflow_row(row: &rusqlite::Row) -> rusqlite::Result<crate::model::workflows::Run> {
    Ok(crate::model::workflows::Run {
        session: row.get(0)?,
        id: row.get(1)?,
        label: row.get(2)?,
        start: row.get(3)?,
        last_activity: row.get(4)?,
        end: row.get(5)?,
        status: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn call_row(row: &rusqlite::Row) -> rusqlite::Result<ToolCall> {
    Ok(ToolCall {
        session: row.get(0)?,
        writer: row.get(1)?,
        id: row.get(2)?,
        start: row.get(3)?,
        end: row.get(4)?,
        command: row.get(5)?,
        description: row.get(6)?,
        category: row.get(7)?,
    })
}

pub fn read_wait_inputs(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<crate::waits::Inputs> {
    let snapshot = conn.unchecked_transaction()?;
    let conn = &snapshot;
    let has_table = |table: &str| {
        conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
    };
    if !has_table("tool_calls")? {
        return Ok(crate::waits::Inputs::default());
    }
    let calls = conn
        .prepare_cached(
            "SELECT session, writer, id, start, end, command, description, category FROM tool_calls
            WHERE start < ?2 AND end > ?1 ORDER BY start, session, writer, id",
        )?
        .query_map(params![window_start, window_end], call_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let permission = conn
        .prepare_cached(
            "SELECT session, '', start, end FROM runs
            WHERE status = ?3 AND session != '' AND start < ?2 AND end > ?1",
        )?
        .query_map(
            params![
                window_start,
                window_end,
                crate::model::status::Status::Permission as i64
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let attention = conn
        .prepare_cached(
            "SELECT session, id, start, end FROM child_attention WHERE start < ?2 AND end > ?1",
        )?
        .query_map(params![window_start, window_end], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut projects = HashMap::new();
    let processes = process_table(conn)?;
    let mut by_run = conn.prepare_cached(&format!(
        "SELECT r.session, a.project FROM runs r JOIN {processes} a
        ON a.pid = r.pid AND a.starttime = r.starttime AND a.boot = r.boot
        WHERE r.session != '' AND r.start < ?2 AND r.end > ?1 ORDER BY r.start"
    ))?;
    for row in by_run.query_map(params![window_start, window_end], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (session, project) = row?;
        projects.insert(session, project);
    }
    let mut by_agent = conn.prepare_cached(&format!(
        "SELECT session, project FROM {processes}
        WHERE session IS NOT NULL AND observed_at < ?2 AND coalesce(ended_at, ?2) > ?1"
    ))?;
    for row in by_agent.query_map(params![window_start, window_end], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (session, project) = row?;
        projects.entry(session).or_insert(project);
    }
    Ok(crate::waits::Inputs {
        calls,
        permission: permission.into_iter().chain(attention).collect(),
        projects,
    })
}

pub fn read_wait_inputs_file(
    path: &Path,
    window_start: i64,
    window_end: i64,
) -> crate::waits::Inputs {
    if !path.exists() {
        return crate::waits::Inputs::default();
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = match Connection::open_with_flags(path, flags) {
        Ok(conn) => conn,
        Err(error) => {
            eprintln!("switchboard: history unreadable: {error}");
            return crate::waits::Inputs::default();
        }
    };
    if let Err(error) = conn.busy_timeout(Duration::from_millis(250)) {
        eprintln!("switchboard: history unreadable: {error}");
        return crate::waits::Inputs::default();
    }
    read_wait_inputs(&conn, window_start, window_end).unwrap_or_else(|error| {
        eprintln!("switchboard: history unreadable: {error}");
        crate::waits::Inputs::default()
    })
}

pub fn read_stored(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Stored> {
    // One snapshot: a writer committing between the queries must not split them.
    let snapshot = conn.unchecked_transaction()?;
    let conn = &snapshot;
    let children = read(conn, window_start, window_end)?;
    let mut workflows: HashMap<(String, String), crate::model::workflows::Run> = children
        .iter()
        .filter(|c| c.kind == ChildKind::Workflow)
        .map(|c| {
            (
                (c.session.clone(), c.id.clone()),
                crate::model::workflows::Run {
                    updated_at: 0,
                    session: c.session.clone(),
                    id: c.id.clone(),
                    label: c.label.clone(),
                    start: c.start,
                    last_activity: c.end,
                    end: Some(c.end),
                    status: "unknown".into(),
                },
            )
        })
        .collect();
    let has_table = |table: &str| {
        conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)
    };
    if has_table("workflows")? {
        let updated = conn.query_row(
            "SELECT count(*) FROM pragma_table_info('workflows') WHERE name='updated_at'",
            [],
            |row| row.get::<_, i64>(0),
        )?;
        let sql = format!(
            "SELECT session,id,name,start,last_activity,end,status,{} FROM workflows
            WHERE start < ?2 AND coalesce(end,last_activity+120000) > ?1",
            if updated > 0 { "updated_at" } else { "0" }
        );
        let mut query = conn.prepare_cached(&sql)?;
        for run in query.query_map(params![window_start, window_end], workflow_row)? {
            let run = run?;
            workflows.insert((run.session.clone(), run.id.clone()), run);
        }
    }
    let workers = if has_table("workflow_workers")? {
        conn.prepare_cached("SELECT session,id,workflow,description,phase FROM workflow_workers w
            WHERE EXISTS (SELECT 1 FROM subagents c WHERE c.session=w.session AND c.id=w.id AND c.start < ?2 AND c.end > ?1)")?
            .query_map(params![window_start, window_end], |row| Ok(crate::model::workflows::Worker {
                session: row.get(0)?, id: row.get(1)?, workflow: row.get(2)?, description: row.get(3)?, phase: row.get(4)?
            }))?.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let processes = process_table(conn)?;
    let (extra, has_extra) = if processes == "agents" {
        ("NULL, NULL, NULL, NULL", false)
    } else {
        ("cwd, parent_pid, parent_starttime, parent_boot", true)
    };
    let mut agents = conn.prepare_cached(&format!(
        "SELECT pid, starttime, boot, harness, project, title, session, observed_at, ended_at, {extra}
        FROM {processes} a WHERE EXISTS (
            SELECT 1 FROM runs r WHERE r.pid = a.pid AND r.starttime = a.starttime
            AND r.boot = a.boot AND r.start < ?2 AND r.end > ?1)
        ORDER BY observed_at, pid, starttime"
    ))?;
    let agents = agents
        .query_map(params![window_start, window_end], |row| {
            Ok(AgentRow {
                key: key_from(row.get(0)?, row.get(1)?, row.get(2)?),
                harness: row.get(3)?,
                project: row.get(4)?,
                title: row.get(5)?,
                session: row.get(6)?,
                observed_at: row.get(7)?,
                ended_at: row.get(8)?,
                cwd: row.get(9)?,
                parent: match (has_extra, row.get::<_, Option<i32>>(10)?) {
                    (true, Some(pid)) => Some(key_from(
                        pid,
                        row.get::<_, Option<i64>>(11)?.unwrap_or(0),
                        row.get::<_, Option<Vec<u8>>>(12)?.unwrap_or_default(),
                    )),
                    _ => None,
                },
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut runs = conn.prepare_cached(
        "SELECT pid, starttime, boot, session, start, end, status FROM runs
        WHERE start < ?2 AND end > ?1 ORDER BY start",
    )?;
    let runs = runs
        .query_map(params![window_start, window_end], |row| {
            Ok(RunRow {
                key: key_from(row.get(0)?, row.get(1)?, row.get(2)?),
                session: row.get(3)?,
                start: row.get(4)?,
                end: row.get(5)?,
                status: row.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut attention = conn.prepare_cached(
        "SELECT session, id, start, end, user_input, placeholder FROM child_attention
        WHERE start < ?2 AND end > ?1 ORDER BY start, session, id",
    )?;
    let attention = attention
        .query_map(params![window_start, window_end], |row| {
            Ok(ClosedAttention {
                session: row.get(0)?,
                id: row.get(1)?,
                start: row.get(2)?,
                end: row.get(3)?,
                user_input: row.get(4)?,
                placeholder: row.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let tool_waits = if has_table("tool_waits")? {
        conn.prepare_cached(
            "SELECT session, writer, start, end FROM tool_waits
            WHERE start < ?2 AND end > ?1 ORDER BY start, session, writer",
        )?
        .query_map(params![window_start, window_end], |row| {
            Ok(crate::settled::ClosedWait {
                session: row.get(0)?,
                writer: row.get(1)?,
                start: row.get(2)?,
                end: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let tool_calls = if has_table("tool_calls")? {
        conn.prepare_cached(
            "SELECT session, writer, id, start, end, command, description, category FROM tool_calls
            WHERE start < ?2 AND end > ?1 ORDER BY start, session, writer, id",
        )?
        .query_map(params![window_start, window_end], call_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let edge = |row: &rusqlite::Row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?));
    let mut activity: Vec<(i64, bool)> = conn
        .prepare_cached(
            "SELECT at, active FROM activity_edges WHERE at < ?1 ORDER BY at DESC, rowid DESC LIMIT 1",
        )?
        .query_map(params![window_start], edge)?
        .collect::<rusqlite::Result<_>>()?;
    let inside: Vec<(i64, bool)> = conn
        .prepare_cached(
            "SELECT at, active FROM activity_edges WHERE at >= ?1 AND at < ?2 ORDER BY at, rowid",
        )?
        .query_map(params![window_start, window_end], edge)?
        .collect::<rusqlite::Result<_>>()?;
    activity.extend(inside);
    let after: Vec<(i64, bool)> = conn
        .prepare_cached(
            "SELECT at, active FROM activity_edges WHERE at >= ?1 ORDER BY at, rowid LIMIT 1",
        )?
        .query_map(params![window_end], edge)?
        .collect::<rusqlite::Result<_>>()?;
    activity.extend(after);
    let mut focus: Vec<(i64, Focus)> = conn
        .prepare_cached(
            "SELECT at, target, pid, starttime, boot, host, remote_boot FROM focus_edges WHERE at < ?1 ORDER BY at DESC, rowid DESC LIMIT 1",
        )?
        .query_map(params![window_start], focus_from)?
        .collect::<rusqlite::Result<_>>()?;
    let inside: Vec<(i64, Focus)> = conn
        .prepare_cached(
            "SELECT at, target, pid, starttime, boot, host, remote_boot FROM focus_edges WHERE at >= ?1 AND at < ?2 ORDER BY at, rowid",
        )?
        .query_map(params![window_start, window_end], focus_from)?
        .collect::<rusqlite::Result<_>>()?;
    focus.extend(inside);
    let after: Vec<(i64, Focus)> = conn
        .prepare_cached(
            "SELECT at, target, pid, starttime, boot, host, remote_boot FROM focus_edges WHERE at >= ?1 ORDER BY at, rowid LIMIT 1",
        )?
        .query_map(params![window_end], focus_from)?
        .collect::<rusqlite::Result<_>>()?;
    focus.extend(after);
    #[cfg(feature = "attention")]
    let (operator, operator_since) = if has_table("operator_contexts")? {
        (
            super::operator::read(conn, window_start, window_end)?,
            super::operator::since(conn)?,
        )
    } else {
        (Vec::new(), None)
    };
    #[cfg(feature = "attention")]
    let input = if has_table("input_edges")? {
        read_input_edges(conn, window_start, window_end)?
    } else {
        Vec::new()
    };
    #[cfg(feature = "attention")]
    let readers = if has_table("reader_edges")? {
        read_reader_edges(conn, window_start, window_end)?
    } else {
        Vec::new()
    };
    Ok(Stored {
        workflows: workflows.into_values().collect(),
        workers,
        agents,
        runs,
        children: children
            .into_iter()
            .filter(|c| c.kind != ChildKind::Workflow)
            .collect(),
        attention,
        tool_waits,
        tool_calls,
        activity,
        focus,
        #[cfg(feature = "attention")]
        operator,
        #[cfg(feature = "attention")]
        input,
        #[cfg(feature = "attention")]
        operator_since,
        #[cfg(feature = "attention")]
        readers,
    })
}

#[cfg(feature = "attention")]
fn read_input_edges(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Vec<(i64, bool)>> {
    let edge = |row: &rusqlite::Row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?));
    let mut input: Vec<(i64, bool)> = conn
        .prepare_cached(
            "SELECT at, active FROM input_edges WHERE at < ?1 ORDER BY at DESC, rowid DESC LIMIT 1",
        )?
        .query_map(params![window_start], edge)?
        .collect::<rusqlite::Result<_>>()?;
    let inside: Vec<(i64, bool)> = conn
        .prepare_cached(
            "SELECT at, active FROM input_edges WHERE at >= ?1 AND at < ?2 ORDER BY at, rowid",
        )?
        .query_map(params![window_start, window_end], edge)?
        .collect::<rusqlite::Result<_>>()?;
    input.extend(inside);
    if input.is_empty() {
        return Ok(input);
    }
    let after: Vec<(i64, bool)> = conn
        .prepare_cached(
            "SELECT at, active FROM input_edges WHERE at >= ?1 ORDER BY at, rowid LIMIT 1",
        )?
        .query_map(params![window_end], edge)?
        .collect::<rusqlite::Result<_>>()?;
    input.extend(after);
    Ok(input)
}

#[cfg(feature = "attention")]
const READER_LOOKBACK_MS: i64 = 86_400_000;

// The last attach before the window opens a span that is still held when the window starts.
#[cfg(feature = "attention")]
fn read_reader_edges(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Vec<(i64, Edge)>> {
    let extra = if has_column(conn, "reader_edges", "title")? {
        "\"window\", resource, title"
    } else {
        "0, '', ''"
    };
    let edge = |row: &rusqlite::Row| -> rusqlite::Result<(i64, Edge)> {
        let at = row.get(0)?;
        if !row.get::<_, bool>(1)? {
            return Ok((at, Edge::ReaderDetach { pid: row.get(2)? }));
        }
        let text = |i: usize| {
            row.get::<_, String>(i)
                .map(|s| (!s.is_empty()).then_some(s))
        };
        Ok((
            at,
            Edge::ReaderAttach {
                pid: row.get(2)?,
                starttime: row.get::<_, i64>(3)?.max(0) as u64,
                agent: text(4)?,
                session: text(5)?,
                window: row.get::<_, i64>(6)?.clamp(0, u32::MAX as i64) as u32,
                resource: row.get(7)?,
                title: row.get(8)?,
            },
        ))
    };
    let mut edges = conn
        .prepare(&format!(
            "SELECT at, attached, pid, starttime, agent, session, {extra} FROM reader_edges r
            WHERE attached = 1 AND at < ?1 AND at >= ?2
            AND NOT EXISTS (SELECT 1 FROM reader_edges d WHERE d.pid = r.pid AND d.at < ?1
                AND (d.at > r.at OR (d.at = r.at AND d.rowid > r.rowid)))
            ORDER BY at, rowid"
        ))?
        .query_map(
            params![window_start, window_start - READER_LOOKBACK_MS],
            edge,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let inside = conn
        .prepare(&format!(
            "SELECT at, attached, pid, starttime, agent, session, {extra} FROM reader_edges
            WHERE at >= ?1 AND at < ?2 ORDER BY at, rowid"
        ))?
        .query_map(params![window_start, window_end], edge)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    edges.extend(inside);
    Ok(edges)
}

pub fn read_stored_file(path: &Path, window_start: i64, window_end: i64) -> Stored {
    if !path.exists() {
        return Stored::default();
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = match Connection::open_with_flags(path, flags) {
        Ok(conn) => conn,
        Err(error) => {
            eprintln!("switchboard: history unreadable: {error}");
            return Stored::default();
        }
    };
    if let Err(error) = conn.busy_timeout(Duration::from_millis(250)) {
        eprintln!("switchboard: history unreadable: {error}");
        return Stored::default();
    }
    read_stored(&conn, window_start, window_end).unwrap_or_else(|error| {
        eprintln!("switchboard: history unreadable: {error}");
        Stored::default()
    })
}

pub fn read_usage(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Vec<Usage>> {
    let mut select = conn.prepare_cached(
        "SELECT session, message, at, pid, starttime, boot, model,
            input, output, cache_read, cache_create, cost_micros, provider FROM usage
        WHERE at >= ?1 AND at < ?2
        ORDER BY at, session, message",
    )?;
    select
        .query_map(params![window_start, window_end], |row| {
            let boot: Vec<u8> = row.get(5)?;
            let count = |i: usize| row.get::<_, i64>(i).map(|n| n.max(0) as u64);
            Ok(Usage {
                session: row.get(0)?,
                message: row.get(1)?,
                child: None,
                at: row.get(2)?,
                key: AgentKey::from_parts(row.get(3)?, count(4)?, boot_from(boot)),
                model: row.get(6)?,
                provider: row.get(12)?,
                tokens: [count(7)?, count(8)?, count(9)?, count(10)?],
                cost_micros: row.get::<_, Option<i64>>(11)?.map(|n| n.max(0) as u64),
            })
        })?
        .collect()
}

pub fn write_plan(conn: &mut Connection, samples: &[crate::plan::Sample]) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut insert = tx.prepare_cached(
            "INSERT OR IGNORE INTO plan_samples (provider, limit_key, at, label, model, percent, resets_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for s in samples {
            insert.execute(params![
                s.provider,
                s.limit,
                s.at,
                s.label,
                s.model,
                s.percent,
                s.resets_at
            ])?;
        }
    }
    tx.commit()
}

pub fn read_plan(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Vec<crate::plan::Sample>> {
    let mut select = conn.prepare_cached(
        "SELECT provider, limit_key, at, label, model, percent, resets_at FROM plan_samples
        WHERE at >= ?1 AND at < ?2 ORDER BY at",
    )?;
    select
        .query_map(params![window_start, window_end], |row| {
            Ok(crate::plan::Sample {
                provider: row.get(0)?,
                limit: row.get(1)?,
                at: row.get(2)?,
                label: row.get(3)?,
                model: row.get(4)?,
                percent: row.get(5)?,
                resets_at: row.get(6)?,
            })
        })?
        .collect()
}

pub fn read_plan_file(path: &Path, window_start: i64, window_end: i64) -> Vec<crate::plan::Sample> {
    if !path.exists() {
        return Vec::new();
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let Ok(conn) = Connection::open_with_flags(path, flags) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_millis(250));
    read_plan(&conn, window_start, window_end).unwrap_or_else(|error| {
        if !error.to_string().contains("no such table") {
            eprintln!("switchboard: plan history unreadable: {error}");
        }
        Vec::new()
    })
}

pub fn read_usage_file(path: &Path, window_start: i64, window_end: i64) -> Vec<Usage> {
    if !path.exists() {
        return Vec::new();
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = match Connection::open_with_flags(path, flags) {
        Ok(conn) => conn,
        Err(error) => {
            eprintln!("switchboard: usage history unreadable: {error}");
            return Vec::new();
        }
    };
    read_usage(&conn, window_start, window_end).unwrap_or_else(|error| {
        eprintln!("switchboard: usage history unreadable: {error}");
        Vec::new()
    })
}

pub fn record_zone(
    conn: &Connection,
    at: i64,
    offset_seconds: i64,
    name: &str,
) -> rusqlite::Result<bool> {
    let last: Option<(i64, String)> = conn
        .query_row(
            "SELECT offset_seconds, name FROM tz_changes ORDER BY at DESC, rowid DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map(Some)
        .or_else(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            error => Err(error),
        })?;
    if last == Some((offset_seconds, name.to_string())) {
        return Ok(false);
    }
    conn.execute(
        "INSERT INTO tz_changes (at, offset_seconds, name) VALUES (?1, ?2, ?3)",
        params![at, offset_seconds, name],
    )?;
    Ok(true)
}

pub fn zone_name() -> String {
    if let Ok(name) = std::env::var("TZ") {
        return name;
    }
    let Ok(target) = std::fs::read_link("/etc/localtime") else {
        return String::new();
    };
    let target = target.to_string_lossy();
    match target.split_once("zoneinfo/") {
        Some((_, name)) => name.to_string(),
        None => String::new(),
    }
}

fn check_zone(path: &Path, conn: &mut Option<Connection>) {
    let now = chrono::Local::now();
    let offset = i64::from(now.offset().local_minus_utc());
    let result = match conn.take() {
        Some(db) => Ok(db),
        None => open(path),
    }
    .and_then(|db| record_zone(&db, now.timestamp_millis(), offset, &zone_name()).map(|_| db));
    match result {
        Ok(db) => *conn = Some(db),
        Err(error) => eprintln!("switchboard: time zone record failed: {error}"),
    }
}

pub fn read(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Vec<Closed>> {
    let (table, label) = subagent_table(conn)?;
    let suspect = if has_suspect_column(conn, table)? {
        "suspect"
    } else {
        "0"
    };
    let kind = if has_column(conn, table, "kind")? {
        "kind".to_owned()
    } else {
        format!("CASE WHEN {LEGACY_WORKFLOW} THEN 'workflow' ELSE 'plain' END")
    };
    let mut select = conn.prepare_cached(&format!(
        "SELECT session, id, {label}, start, end, {suspect}, {kind} FROM {table}
        WHERE start < ?2 AND end > ?1
        ORDER BY start, session, id"
    ))?;
    select
        .query_map(params![window_start, window_end], |row| {
            Ok(Closed {
                session: row.get(0)?,
                id: row.get(1)?,
                label: row.get(2)?,
                start: row.get(3)?,
                end: row.get(4)?,
                suspect: row.get(5)?,
                kind: ChildKind::parse(&row.get::<_, String>(6)?),
            })
        })?
        .collect()
}

pub fn read_file(path: &Path, window_start: i64, window_end: i64) -> Vec<Closed> {
    if !path.exists() {
        return Vec::new();
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = match Connection::open_with_flags(path, flags) {
        Ok(conn) => conn,
        Err(error) => {
            eprintln!("switchboard: child history unreadable: {error}");
            return Vec::new();
        }
    };
    read(&conn, window_start, window_end).unwrap_or_else(|error| {
        eprintln!("switchboard: child history unreadable: {error}");
        Vec::new()
    })
}

pub fn spawn(path: PathBuf, retry: Duration) -> io::Result<(Sender<Message>, JoinHandle<()>)> {
    let (sender, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("sb-history".into())
        .spawn(move || run(&path, receiver, retry, None, &Flushed::default()))?;
    Ok((sender, thread))
}

pub type Started = (Sender<Message>, Receiver<Vec<Event>>, JoinHandle<()>);

pub fn start(path: PathBuf, retry: Duration) -> io::Result<Started> {
    start_with(path, retry, Flushed::default())
}

pub(super) fn start_with(path: PathBuf, retry: Duration, flushed: Flushed) -> io::Result<Started> {
    let (sender, receiver) = mpsc::channel();
    let (replay, journal) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("sb-history".into())
        .spawn(move || run(&path, receiver, retry, Some(replay), &flushed))?;
    Ok((sender, journal, thread))
}

fn recover(path: &Path, conn: &mut Option<Connection>) -> Vec<Event> {
    let result = match conn.take() {
        Some(db) => Ok(db),
        None => open(path),
    }
    .and_then(|db| journal::read_live(&db).map(|events| (db, events)));
    match result {
        Ok((db, events)) => {
            *conn = Some(db);
            events
        }
        Err(error) => {
            eprintln!("switchboard: journal unreadable: {error}");
            Vec::new()
        }
    }
}

fn retain(path: &Path, conn: &mut Option<Connection>) {
    let now = chrono::Utc::now().timestamp_millis();
    let result = match conn.take() {
        Some(db) => Ok(db),
        None => open(path),
    }
    .and_then(|db| journal::retain(&db, now).map(|_| db));
    match result {
        Ok(db) => *conn = Some(db),
        Err(error) => eprintln!("switchboard: event retention failed: {error}"),
    }
}

fn run(
    path: &Path,
    receiver: Receiver<Message>,
    retry: Duration,
    replay: Option<Sender<Vec<Event>>>,
    flushed: &Flushed,
) {
    let mut conn = None;
    // Startup replay is read before the priority drops so navigation comes up fast.
    if let Some(replay) = replay {
        let _ = replay.send(recover(path, &mut conn));
    }
    crate::sys::lower_thread_priority();
    let mut pending = Pending::default();
    let mut delay = retry;
    let mut zone_checked = Instant::now();
    let mut retained = Instant::now();
    check_zone(path, &mut conn);
    retain(path, &mut conn);
    loop {
        if zone_checked.elapsed() >= ZONE_CHECK {
            zone_checked = Instant::now();
            check_zone(path, &mut conn);
        }
        if retained.elapsed() >= RETENTION_CHECK {
            retained = Instant::now();
            retain(path, &mut conn);
        }
        if pending.is_empty() {
            let wait = ZONE_CHECK.saturating_sub(zone_checked.elapsed());
            match receiver.recv_timeout(wait) {
                Ok(record) => pending.merge(record),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        // Records arriving within a second share one transaction.
        let batch_end = Instant::now() + BATCH;
        loop {
            let left = batch_end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match receiver.recv_timeout(left) {
                Ok(record) => pending.merge(record),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    if let Err(error) = flush(path, &mut conn, &mut pending, flushed) {
                        eprintln!("switchboard: child history lost at shutdown: {error}");
                    }
                    return;
                }
            }
        }
        match flush(path, &mut conn, &mut pending, flushed) {
            Ok(()) => {
                delay = retry;
                continue;
            }
            Err(error) => eprintln!("switchboard: child history write failed: {error}"),
        }
        let deadline = Instant::now() + delay;
        delay = (delay * 2).min(RETRY_CAP);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            match receiver.recv_timeout(left) {
                Ok(record) => pending.merge(record),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    if let Err(error) = flush(path, &mut conn, &mut pending, flushed) {
                        eprintln!("switchboard: child history lost at shutdown: {error}");
                    }
                    return;
                }
            }
        }
    }
}

#[derive(Default)]
struct Pending {
    workflows: HashMap<(String, String), crate::model::workflows::Run>,
    workers: HashMap<(String, String), crate::model::workflows::Worker>,
    children: HashMap<(String, String), Vec<Closed>>,
    waits: HashMap<(String, String, i64), crate::settled::ClosedWait>,
    usage: HashMap<(String, String), (i64, Usage)>,
    calls: HashMap<(String, String, String), ToolCall>,
    agents: HashMap<AgentKey, AgentRow>,
    sessions: HashMap<String, SessionRow>,
    bindings: Vec<BindingChange>,
    runs: HashMap<(AgentKey, String, i64), RunRow>,
    revised: HashMap<(AgentKey, String), i64>,
    attention: HashMap<(String, String, i64), ClosedAttention>,
    activity: Vec<(i64, bool)>,
    focus: Vec<(i64, Focus)>,
    #[cfg(feature = "attention")]
    attention_edges: Vec<(i64, Edge)>,
    #[cfg(feature = "attention")]
    operator: Vec<OperatorRow>,
    journal: Vec<journal::Entry>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.children.is_empty()
            && self.waits.is_empty()
            && self.workflows.is_empty()
            && self.workers.is_empty()
            && self.usage.is_empty()
            && self.calls.is_empty()
            && self.agents.is_empty()
            && self.sessions.is_empty()
            && self.bindings.is_empty()
            && self.runs.is_empty()
            && self.revised.is_empty()
            && self.attention.is_empty()
            && self.activity.is_empty()
            && self.focus.is_empty()
            && self.attention_edges_empty()
            && self.operator_empty()
            && self.journal.is_empty()
    }

    fn operator_empty(&self) -> bool {
        #[cfg(feature = "attention")]
        return self.operator.is_empty();
        #[cfg(not(feature = "attention"))]
        true
    }

    fn attention_edges_empty(&self) -> bool {
        #[cfg(feature = "attention")]
        return self.attention_edges.is_empty();
        #[cfg(not(feature = "attention"))]
        true
    }

    fn merge(&mut self, record: Message) {
        match record {
            Message::Closed(batch) => self.merge_children(batch),
            Message::Usage { at, usage } => self.merge_usage(at, usage),
            Message::ToolCall(call) => self.merge_call(call),
            Message::Settled(settled) => self.merge_settled(settled),
            Message::Journal(entries) => self.journal.extend(entries),
        }
    }

    fn merge_settled(&mut self, settled: Settled) {
        for run in settled.workflows {
            let id = (run.session.clone(), run.id.clone());
            if let Some(old) = self.workflows.get_mut(&id) {
                old.merge(run);
            } else {
                self.workflows.insert(id, run);
            }
        }
        for worker in settled.workers {
            self.workers
                .insert((worker.session.clone(), worker.id.clone()), worker);
        }
        for row in settled.agents {
            self.agents.insert(row.key, row);
        }
        for row in settled.sessions {
            let Some(old) = self.sessions.remove(&row.session) else {
                self.sessions.insert(row.session.clone(), row);
                continue;
            };
            let merged = SessionRow {
                provider: row.provider.or(old.provider),
                model: row.model.or(old.model),
                parent_session: row.parent_session.or(old.parent_session),
                parent_kind: row.parent_kind.or(old.parent_kind),
                project: if row.project.is_empty() {
                    old.project
                } else {
                    row.project
                },
                title: if row.title.is_empty() {
                    old.title
                } else {
                    row.title
                },
                seen: row.seen.max(old.seen),
                ..row
            };
            self.sessions.insert(merged.session.clone(), merged);
        }
        self.bindings.extend(settled.bindings);
        for (key, session, from) in settled.revised {
            self.runs
                .retain(|(k, s, start), _| *k != key || *s != session || *start < from);
            let at = self.revised.entry((key, session)).or_insert(from);
            *at = (*at).min(from);
        }
        for row in settled.runs {
            self.runs
                .insert((row.key, row.session.clone(), row.start), row);
        }
        for row in settled.attention {
            let id = (row.session.clone(), row.id.clone(), row.start);
            let Some(old) = self.attention.get_mut(&id) else {
                self.attention.insert(id, row);
                continue;
            };
            old.end = old.end.max(row.end);
            old.user_input = row.user_input;
            old.placeholder = row.placeholder;
        }
        for wait in settled.tool_waits {
            let id = (wait.session.clone(), wait.writer.clone(), wait.start);
            let end = self
                .waits
                .get(&id)
                .map_or(wait.end, |old| old.end.max(wait.end));
            self.waits
                .insert(id, crate::settled::ClosedWait { end, ..wait });
        }
        self.activity.extend(settled.activity);
        self.focus.extend(settled.focus);
        #[cfg(feature = "attention")]
        self.attention_edges.extend(settled.attention_edges);
        #[cfg(feature = "attention")]
        self.operator.extend(settled.operator);
    }

    fn merge_call(&mut self, call: ToolCall) {
        let id = (call.session.clone(), call.writer.clone(), call.id.clone());
        if self.calls.get(&id).is_some_and(|old| old.end > call.end) {
            return;
        }
        self.calls.insert(id, call);
    }

    fn merge_usage(&mut self, at: i64, usage: Usage) {
        let id = (usage.session.clone(), usage.message.clone());
        if self
            .usage
            .get(&id)
            .is_some_and(|(old_at, old)| *old_at > at || *old == usage)
        {
            return;
        }
        self.usage.insert(id, (at, usage));
    }

    fn merge_children(&mut self, batch: Vec<Closed>) {
        for child in batch {
            let spans = self
                .children
                .entry((child.session.clone(), child.id.clone()))
                .or_default();
            fold_span(spans, child);
        }
    }
}

fn flush(
    path: &Path,
    conn: &mut Option<Connection>,
    pending: &mut Pending,
    flushed: &Flushed,
) -> rusqlite::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let mut db = match conn.take() {
        Some(db) => db,
        None => open(path)?,
    };
    flush_into(&mut db, pending, flushed)?;
    *conn = Some(db);
    Ok(())
}

fn flush_into(
    db: &mut Connection,
    pending: &mut Pending,
    flushed: &Flushed,
) -> rusqlite::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    // Journal rows are not idempotent, so they leave pending as soon as they commit.
    journal::write(db, &pending.journal)?;
    pending.journal.clear();
    let closed: Vec<_> = pending.children.values().flatten().cloned().collect();
    write(db, &closed)?;
    let reports: Vec<_> = pending.usage.values().cloned().collect();
    write_usage(db, &reports)?;
    let calls: Vec<_> = pending.calls.values().cloned().collect();
    write_calls(db, &calls)?;
    let settled = Settled {
        workflows: pending.workflows.values().cloned().collect(),
        workers: pending.workers.values().cloned().collect(),
        agents: pending.agents.values().cloned().collect(),
        sessions: pending.sessions.values().cloned().collect(),
        bindings: pending.bindings.clone(),
        runs: pending.runs.values().cloned().collect(),
        revised: pending
            .revised
            .iter()
            .map(|((key, session), from)| (*key, session.clone(), *from))
            .collect(),
        attention: pending.attention.values().cloned().collect(),
        tool_waits: pending.waits.values().cloned().collect(),
        activity: pending.activity.clone(),
        focus: pending.focus.clone(),
        #[cfg(feature = "attention")]
        attention_edges: pending.attention_edges.clone(),
        #[cfg(feature = "attention")]
        operator: pending.operator.clone(),
    };
    write_settled(db, &settled)?;
    if let Some(at) = pending.activity.iter().map(|edge| edge.0).max() {
        flushed.activity.fetch_max(at, Ordering::Release);
    }
    if let Some(at) = pending.focus.iter().map(|edge| edge.0).max() {
        flushed.focus.fetch_max(at, Ordering::Release);
    }
    *pending = Pending::default();
    Ok(())
}

pub struct Writer {
    pub(super) sender: Sender<Message>,
    thread: Option<JoinHandle<()>>,
    flushed: Flushed,
    pub(super) log: EdgeLog,
    pub(super) entries: Vec<journal::Entry>,
    #[cfg(feature = "attention")]
    recent: Vec<(Instant, OperatorRow)>,
    #[cfg(feature = "attention")]
    recent_readers: Vec<(Instant, i64, Edge)>,
}

const HISTORY_RETRY: Duration = Duration::from_secs(1);
const HISTORY_DRAIN: Duration = Duration::from_secs(2);
#[cfg(feature = "attention")]
const OPERATOR_RECENT: Duration = Duration::from_secs(10);

impl Writer {
    pub(super) fn open(path: PathBuf) -> io::Result<(Writer, Vec<Event>)> {
        let flushed = Flushed::default();
        let (sender, journal, thread) = start_with(path, HISTORY_RETRY, flushed.clone())?;
        let events = journal.recv().unwrap_or_default();
        let writer = Writer {
            sender,
            thread: Some(thread),
            flushed,
            log: EdgeLog::new(),
            entries: Vec::new(),
            #[cfg(feature = "attention")]
            recent: Vec::new(),
            #[cfg(feature = "attention")]
            recent_readers: Vec::new(),
        };
        Ok((writer, events))
    }

    pub fn detached(sender: Sender<Message>) -> Writer {
        Writer {
            sender,
            thread: None,
            flushed: Flushed::default(),
            log: EdgeLog::new(),
            entries: Vec::new(),
            #[cfg(feature = "attention")]
            recent: Vec::new(),
            #[cfg(feature = "attention")]
            recent_readers: Vec::new(),
        }
    }

    #[cfg(feature = "attention")]
    pub(super) fn operator(&mut self, rows: Vec<OperatorRow>) -> bool {
        let now = Instant::now();
        self.recent
            .retain(|(at, _)| now.duration_since(*at) < OPERATOR_RECENT);
        self.recent
            .extend(rows.iter().cloned().map(|row| (now, row)));
        let settled = Settled {
            operator: rows,
            ..Settled::default()
        };
        self.sender.send(Message::Settled(settled)).is_ok()
    }

    #[cfg(feature = "attention")]
    pub(super) fn recent_operator(&self) -> Vec<OperatorRow> {
        let now = Instant::now();
        self.recent
            .iter()
            .filter(|(at, _)| now.duration_since(*at) < OPERATOR_RECENT)
            .map(|(_, row)| row.clone())
            .collect()
    }

    #[cfg(feature = "attention")]
    pub(super) fn recent_readers(&self) -> Vec<(i64, Edge)> {
        let now = Instant::now();
        self.recent_readers
            .iter()
            .filter(|(seen, _, _)| now.duration_since(*seen) < OPERATOR_RECENT)
            .map(|(_, at, edge)| (*at, edge.clone()))
            .collect()
    }

    pub(super) fn record(&mut self, settled: Settled, closed: Vec<Closed>) -> bool {
        self.log
            .trim_flushed(self.flushed.activity_at(), self.flushed.focus_at());
        let entries = std::mem::take(&mut self.entries);
        let mut sent = true;
        if !entries.is_empty() {
            sent &= self.sender.send(Message::Journal(entries)).is_ok();
        }
        if !closed.is_empty() {
            sent &= self.sender.send(Message::Closed(closed)).is_ok();
        }
        if !settled.is_empty() {
            sent &= self.sender.send(Message::Settled(settled)).is_ok();
        }
        sent
    }

    pub(super) fn edge(&mut self, at: i64, edge: Edge) -> bool {
        #[cfg(feature = "attention")]
        if !matches!(edge, Edge::Activity(_) | Edge::Focus(_)) {
            if matches!(edge, Edge::ReaderAttach { .. } | Edge::ReaderDetach { .. }) {
                let now = Instant::now();
                self.recent_readers
                    .retain(|(seen, _, _)| now.duration_since(*seen) < OPERATOR_RECENT);
                self.recent_readers.push((now, at, edge.clone()));
            }
            let settled = Settled {
                attention_edges: vec![(at, edge)],
                ..Settled::default()
            };
            return self.sender.send(Message::Settled(settled)).is_ok();
        }
        if !self.log.push(at, edge) {
            return true;
        }
        let new = self.log.take_new();
        let settled = Settled {
            activity: new.activity,
            focus: new.focus,
            ..Settled::default()
        };
        self.sender.send(Message::Settled(settled)).is_ok()
    }

    pub(super) fn close(self) {
        let Writer { sender, thread, .. } = self;
        drop(sender);
        // The writer gets a bounded wait for its final write, then is left behind.
        let deadline = Instant::now() + HISTORY_DRAIN;
        while thread.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: i64, end: i64, suspect: bool) -> Closed {
        Closed {
            session: "s".into(),
            id: "c".into(),
            label: "a".into(),
            start,
            end,
            suspect,
            kind: ChildKind::Plain,
        }
    }

    #[test]
    fn should_merge_spans_by_the_same_truth_table_when_stored_in_sql_and_in_the_pending_batch() {
        // (existing, incoming, expected)
        let cases = [
            (
                span(100, 200, false),
                span(50, 300, false),
                span(50, 300, false),
            ),
            (
                span(100, 200, false),
                span(150, 160, false),
                span(100, 200, false),
            ),
            (
                span(100, 200, true),
                span(150, 160, false),
                span(150, 160, false),
            ),
            (
                span(100, 200, true),
                span(50, 300, false),
                span(50, 300, false),
            ),
            (
                span(100, 200, false),
                span(50, 300, true),
                span(100, 200, false),
            ),
            (
                span(100, 200, true),
                span(50, 300, true),
                span(50, 300, true),
            ),
            (
                span(100, 200, true),
                span(150, 160, true),
                span(100, 200, true),
            ),
        ];
        for (n, (existing, incoming, expected)) in cases.into_iter().enumerate() {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.execute_batch(
                "CREATE TABLE subagents (session TEXT NOT NULL, id TEXT NOT NULL, type TEXT NOT NULL,
                start INTEGER NOT NULL, end INTEGER NOT NULL, suspect INTEGER NOT NULL DEFAULT 0,
                legacy INTEGER NOT NULL DEFAULT 0, kind TEXT NOT NULL DEFAULT 'plain',
                PRIMARY KEY (session, id, start))",
            )
            .unwrap();
            write(&mut conn, std::slice::from_ref(&existing)).unwrap();
            write(&mut conn, std::slice::from_ref(&incoming)).unwrap();
            assert_eq!(
                read(&conn, 0, 1000).unwrap(),
                vec![expected.clone()],
                "sql case {n}"
            );
            let mut pending = Pending::default();
            pending.merge_children(vec![existing]);
            pending.merge_children(vec![incoming]);
            let merged: Vec<_> = pending.children.into_values().flatten().collect();
            assert_eq!(merged, vec![expected], "pending case {n}");
        }
    }
}
