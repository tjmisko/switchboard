use crate::{
    Harness,
    model::{events::Usage, status::Status},
    pricing::{self, Catalog, Source},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

pub const VERSION: u32 = 1;
pub const NEWEST_SCHEMA: i64 = 10;
pub const OLDEST_SCHEMA: i64 = 9;
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 1000;
pub const SESSION_ENV: [(&str, &str); 3] = [
    ("CLAUDE_CODE_SESSION_ID", "claude"),
    ("CODEX_THREAD_ID", "codex"),
    ("PI_SESSION_ID", "pi"),
];

pub fn error(message: impl Into<String>) -> Value {
    json!({"v": VERSION, "error": message.into()})
}

pub fn is_error(value: &Value) -> bool {
    value.get("error").is_some()
}

pub fn open_read_only(path: &Path) -> Result<Connection, String> {
    if !path.exists() {
        return Err(format!("history database not found at {}", path.display()));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(|e| format!("cannot open history database: {e}"))?;
    conn.busy_timeout(Duration::from_millis(250)).map_err(|e| format!("cannot open history database: {e}"))?;
    check_schema(&conn)?;
    Ok(conn)
}

pub fn check_schema(conn: &Connection) -> Result<(), String> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| format!("cannot read history database: {e}"))?;
    if version > NEWEST_SCHEMA {
        return Err(format!(
            "history schema v{version} is newer than this binary understands (v{NEWEST_SCHEMA}); upgrade switchboard"
        ));
    }
    if version < OLDEST_SCHEMA {
        return Err(format!(
            "history schema v{version} is older than v{OLDEST_SCHEMA}; start the daemon once to migrate it"
        ));
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

enum Target {
    Session(String),
    Process { pid: i64, starttime: Option<i64> },
}

fn parse_target(text: &str) -> Result<Target, String> {
    if text.is_empty() {
        return Err("empty session or process argument".into());
    }
    let (head, tail) = match text.split_once(':') {
        Some((head, tail)) => (head, Some(tail)),
        None => (text, None),
    };
    if head.is_empty() || !head.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(Target::Session(text.into()));
    }
    let bad = || format!("invalid process argument {text:?}, expected pid or pid:starttime");
    let pid = head.parse().map_err(|_| bad())?;
    match tail {
        None => Ok(Target::Process { pid, starttime: None }),
        Some(tail) => {
            let starttime = tail.parse::<u64>().ok().and_then(|n| i64::try_from(n).ok()).ok_or_else(bad)?;
            Ok(Target::Process { pid, starttime: Some(starttime) })
        }
    }
}

fn session_exists(conn: &Connection, session: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM agents WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM usage WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM tool_calls WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM children WHERE session = ?1)",
        [session],
        |row| row.get(0),
    )
}

type ProcessRow = (i64, i64, Vec<u8>);

fn process_value(conn: &Connection, key: &ProcessRow) -> rusqlite::Result<Value> {
    let agent = conn
        .query_row(
            "SELECT harness, project, title, observed_at, ended_at FROM agents
            WHERE pid = ?1 AND starttime = ?2 AND boot = ?3",
            params![key.0, key.1, key.2],
            |row| {
                Ok(json!({
                    "harness": row.get::<_, String>(0)?,
                    "project": row.get::<_, String>(1)?,
                    "title": row.get::<_, String>(2)?,
                    "observed_at": row.get::<_, i64>(3)?,
                    "ended_at": row.get::<_, Option<i64>>(4)?,
                }))
            },
        )
        .optional()?;
    let mut process = json!({"pid": key.0, "starttime": key.1, "boot": hex(&key.2)});
    if let Some(Value::Object(fields)) = agent {
        process.as_object_mut().unwrap().extend(fields);
    }
    Ok(process)
}

fn process_sessions(conn: &Connection, key: &ProcessRow) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT session, min(start), max(end) FROM runs
        WHERE pid = ?1 AND starttime = ?2 AND boot = ?3 AND session != ''
        GROUP BY session ORDER BY max(end), session",
    )?;
    stmt.query_map(params![key.0, key.1, key.2], |row| {
        Ok(json!({"session": row.get::<_, String>(0)?, "first_start": row.get::<_, i64>(1)?, "last_end": row.get::<_, i64>(2)?}))
    })?
    .collect()
}

fn latest_process(conn: &Connection, session: &str) -> rusqlite::Result<Option<ProcessRow>> {
    let by_run = conn
        .query_row(
            "SELECT pid, starttime, boot FROM runs WHERE session = ?1 ORDER BY end DESC, start DESC LIMIT 1",
            [session],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if by_run.is_some() {
        return Ok(by_run);
    }
    conn.query_row(
        "SELECT pid, starttime, boot FROM agents WHERE session = ?1 ORDER BY observed_at DESC LIMIT 1",
        [session],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
}

fn identity(conn: &Connection, session: &str) -> rusqlite::Result<Value> {
    let process = latest_process(conn, session)?;
    let sessions = match &process {
        Some(key) => process_sessions(conn, key)?,
        None => Vec::new(),
    };
    let process = match &process {
        Some(key) => process_value(conn, key)?,
        None => Value::Null,
    };
    Ok(json!({"v": VERSION, "found": true, "session": session, "sessions": sessions, "process": process}))
}

fn not_found(target: &str) -> Value {
    json!({"v": VERSION, "found": false, "query": target})
}

fn lookup_inner(conn: &Connection, target: &str) -> Result<Value, String> {
    let sql = |e: rusqlite::Error| format!("history query failed: {e}");
    match parse_target(target)? {
        Target::Session(session) => {
            if !session_exists(conn, &session).map_err(sql)? {
                return Ok(not_found(target));
            }
            identity(conn, &session).map_err(sql)
        }
        Target::Process { pid, starttime } => {
            let key: Option<ProcessRow> = conn
                .query_row(
                    "SELECT pid, starttime, boot FROM (
                        SELECT pid, starttime, boot, max(end) AS seen FROM runs
                        WHERE pid = ?1 AND (?2 IS NULL OR starttime = ?2)
                        GROUP BY pid, starttime, boot
                        UNION ALL
                        SELECT pid, starttime, boot, observed_at FROM agents
                        WHERE pid = ?1 AND (?2 IS NULL OR starttime = ?2)
                    ) ORDER BY seen DESC LIMIT 1",
                    params![pid, starttime],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(sql)?;
            let Some(key) = key else { return Ok(not_found(target)) };
            let sessions = process_sessions(conn, &key).map_err(sql)?;
            let latest = sessions.last().and_then(|s| s["session"].as_str().map(String::from));
            let latest = match latest {
                Some(latest) => Some(latest),
                None => conn
                    .query_row(
                        "SELECT session FROM agents WHERE pid = ?1 AND starttime = ?2 AND boot = ?3",
                        params![key.0, key.1, key.2],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .map_err(sql)?
                    .flatten(),
            };
            let process = process_value(conn, &key).map_err(sql)?;
            Ok(json!({"v": VERSION, "found": true, "session": latest, "sessions": sessions, "process": process}))
        }
    }
}

pub fn lookup(conn: &Connection, target: &str) -> Value {
    lookup_inner(conn, target).unwrap_or_else(error)
}

fn harness_of(identity: &Value) -> Option<Harness> {
    Harness::from_name(identity["process"]["harness"].as_str()?)
}

fn usage_value(conn: &Connection, session: &str, harness: Option<Harness>, prices: Option<&Catalog>) -> rusqlite::Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT model, input, output, cache_read, cache_create, cost_micros FROM usage
        WHERE session = ?1 ORDER BY model",
    )?;
    let rows = stmt.query_map([session], |row| {
        Ok((
            row.get::<_, String>(0)?,
            [row.get::<_, i64>(1)?, row.get(2)?, row.get(3)?, row.get(4)?],
            row.get::<_, Option<i64>>(5)?,
        ))
    })?;
    struct Sum {
        model: String,
        messages: i64,
        tokens: [i64; 4],
        micros: i64,
        priced: i64,
        reported: i64,
    }
    let mut sums: Vec<Sum> = Vec::new();
    for row in rows {
        let (model, tokens, cost) = row?;
        if sums.last().is_none_or(|s| s.model != model) {
            sums.push(Sum { model: model.clone(), messages: 0, tokens: [0; 4], micros: 0, priced: 0, reported: 0 });
        }
        let sum = sums.last_mut().unwrap();
        let report = Usage {
            at: 0,
            key: crate::process::ProcessKey { pid: 0, starttime: 0, boot: 0 }.into(),
            session: session.into(),
            message: String::new(),
            model,
            provider: None,
            tokens: tokens.map(|t| t.max(0) as u64),
            cost_micros: cost.map(|c| c.max(0) as u64),
        };
        let estimate = pricing::estimate(prices, &report, harness, None);
        sum.messages += 1;
        for (total, t) in sum.tokens.iter_mut().zip(tokens) {
            *total += t;
        }
        if let Some(micros) = estimate.micros {
            sum.micros += micros as i64;
            sum.priced += 1;
        }
        if estimate.source == Source::Reported {
            sum.reported += 1;
        }
    }
    let models: Vec<Value> = sums
        .iter()
        .map(|s| {
            json!({
                "model": s.model,
                "messages": s.messages,
                "input": s.tokens[0],
                "output": s.tokens[1],
                "cache_read": s.tokens[2],
                "cache_create": s.tokens[3],
                "cost_micros": (s.priced > 0).then_some(s.micros),
                "cost_complete": s.priced == s.messages,
                "reported_messages": s.reported,
            })
        })
        .collect();
    let total = |i: usize| sums.iter().map(|s| s.tokens[i]).sum::<i64>();
    let priced = sums.iter().any(|s| s.priced > 0);
    Ok(json!({
        "models": models,
        "input": total(0),
        "output": total(1),
        "cache_read": total(2),
        "cache_create": total(3),
        "cost_micros": priced.then(|| sums.iter().map(|s| s.micros).sum::<i64>()),
        "cost_complete": sums.iter().all(|s| s.priced == s.messages),
    }))
}

fn grouped(conn: &Connection, sql: &str, session: &str, name: &str) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(sql)?;
    stmt.query_map([session], |row| {
        Ok(json!({name: row.get::<_, String>(0)?, "count": row.get::<_, i64>(1)?, "ms": row.get::<_, i64>(2)?}))
    })?
    .collect()
}

fn tools_value(conn: &Connection, session: &str) -> rusqlite::Result<Value> {
    let totals = |table: &str| -> rusqlite::Result<(i64, i64)> {
        conn.query_row(
            &format!("SELECT count(*), coalesce(sum(end - start), 0) FROM {table} WHERE session = ?1"),
            [session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    };
    let calls = totals("tool_calls")?;
    let waits = totals("tool_waits")?;
    Ok(json!({
        "calls": {
            "count": calls.0,
            "ms": calls.1,
            "by_category": grouped(conn, "SELECT category, count(*), sum(end - start) FROM tool_calls WHERE session = ?1 GROUP BY category ORDER BY category", session, "category")?,
            "by_writer": grouped(conn, "SELECT writer, count(*), sum(end - start) FROM tool_calls WHERE session = ?1 GROUP BY writer ORDER BY writer", session, "writer")?,
        },
        "waits": {
            "count": waits.0,
            "ms": waits.1,
            "by_writer": grouped(conn, "SELECT writer, count(*), sum(end - start) FROM tool_waits WHERE session = ?1 GROUP BY writer ORDER BY writer", session, "writer")?,
        },
    }))
}

fn children_value(conn: &Connection, session: &str) -> rusqlite::Result<Value> {
    let mut stmt = conn.prepare("SELECT id, label, start, end FROM children WHERE session = ?1 ORDER BY start, id")?;
    let rows: Vec<Value> = stmt
        .query_map([session], |row| {
            Ok(json!({"id": row.get::<_, String>(0)?, "label": row.get::<_, String>(1)?, "start": row.get::<_, i64>(2)?, "end": row.get::<_, i64>(3)?}))
        })?
        .collect::<Result<_, _>>()?;
    Ok(json!({"count": rows.len(), "items": rows}))
}

fn runs_value(conn: &Connection, session: &str) -> rusqlite::Result<Value> {
    let (count, first, last): (i64, Option<i64>, Option<i64>) = conn.query_row(
        "SELECT count(*), min(start), max(end) FROM runs WHERE session = ?1",
        [session],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let mut stmt = conn.prepare(
        "SELECT status, count(*), sum(end - start) FROM runs WHERE session = ?1 GROUP BY status ORDER BY status",
    )?;
    let by_status: Vec<Value> = stmt
        .query_map([session], |row| {
            let status = Status::from_u8(row.get::<_, i64>(0)?.clamp(0, 255) as u8);
            Ok(json!({"status": status.name(), "count": row.get::<_, i64>(1)?, "ms": row.get::<_, i64>(2)?}))
        })?
        .collect::<Result<_, _>>()?;
    Ok(json!({"count": count, "first_seen": first, "last_seen": last, "by_status": by_status}))
}

fn session_stats_inner(conn: &Connection, session: &str, prices: Option<&Catalog>) -> Result<Value, String> {
    let sql = |e: rusqlite::Error| format!("history query failed: {e}");
    if session.is_empty() {
        return Err("empty session argument".into());
    }
    if !session_exists(conn, session).map_err(sql)? {
        return Ok(not_found(session));
    }
    let mut value = identity(conn, session).map_err(sql)?;
    let harness = harness_of(&value);
    let fields = [
        ("usage", usage_value(conn, session, harness, prices)),
        ("tools", tools_value(conn, session)),
        ("children", children_value(conn, session)),
        ("runs", runs_value(conn, session)),
    ];
    let object = value.as_object_mut().unwrap();
    for (name, field) in fields {
        object.insert(name.into(), field.map_err(sql)?);
    }
    Ok(value)
}

pub fn session_stats(conn: &Connection, session: &str, prices: Option<&Catalog>) -> Value {
    session_stats_inner(conn, session, prices).unwrap_or_else(error)
}

pub fn session_stats_cached(conn: &Connection, session: &str) -> Value {
    let prices = pricing::load_cached(&pricing::cache_path());
    session_stats(conn, session, prices.as_ref())
}

#[derive(Default, Clone, Debug)]
pub struct ListQuery {
    pub project: Option<String>,
    pub harness: Option<String>,
    pub status: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub after: Option<String>,
    pub limit: Option<usize>,
}

fn parse_cursor(cursor: &str) -> Result<(i64, String), String> {
    let bad = || format!("invalid cursor {cursor:?}");
    let (seen, session) = cursor.split_once(':').ok_or_else(bad)?;
    Ok((seen.parse().map_err(|_| bad())?, session.to_string()))
}

fn list_inner(conn: &Connection, query: &ListQuery) -> Result<Value, String> {
    let sql = |e: rusqlite::Error| format!("history query failed: {e}");
    let limit = match query.limit {
        Some(0) => return Err("limit must be at least 1".into()),
        Some(n) => n.min(MAX_LIMIT),
        None => DEFAULT_LIMIT,
    };
    let status = match &query.status {
        None => None,
        Some(name) => Some(
            Status::ALL
                .into_iter()
                .find(|s| s.name() == name)
                .ok_or_else(|| format!("unknown status {name:?}"))? as i64,
        ),
    };
    let cursor = query.after.as_deref().map(parse_cursor).transpose()?;
    let (after_seen, after_session) = match cursor {
        Some((seen, session)) => (Some(seen), Some(session)),
        None => (None, None),
    };
    let mut stmt = conn
        .prepare(
            "WITH s AS (
                SELECT session, min(start) AS first_seen, max(end) AS last_seen FROM runs
                WHERE session != '' GROUP BY session
            ), t AS (
                SELECT s.*,
                    (SELECT r.pid || ':' || r.starttime || ':' || hex(r.boot) FROM runs r WHERE r.session = s.session ORDER BY r.end DESC, r.start DESC LIMIT 1) AS process,
                    (SELECT r.status FROM runs r WHERE r.session = s.session ORDER BY r.end DESC, r.start DESC LIMIT 1) AS status,
                    (SELECT a.harness FROM runs r JOIN agents a ON a.pid = r.pid AND a.starttime = r.starttime AND a.boot = r.boot
                        WHERE r.session = s.session ORDER BY r.end DESC, r.start DESC LIMIT 1) AS harness,
                    (SELECT a.project FROM runs r JOIN agents a ON a.pid = r.pid AND a.starttime = r.starttime AND a.boot = r.boot
                        WHERE r.session = s.session ORDER BY r.end DESC, r.start DESC LIMIT 1) AS project
                FROM s
                WHERE (?1 IS NULL OR last_seen >= ?1) AND (?2 IS NULL OR first_seen <= ?2)
                    AND (?3 IS NULL OR (last_seen, session) < (?3, ?4))
            )
            SELECT session, first_seen, last_seen, status, harness, project, process FROM t
            WHERE (?5 IS NULL OR project = ?5) AND (?6 IS NULL OR harness = ?6) AND (?7 IS NULL OR status = ?7)
            ORDER BY last_seen DESC, session DESC LIMIT ?8",
        )
        .map_err(sql)?;
    let rows = stmt
        .query_map(
            params![query.since, query.until, after_seen, after_session, query.project, query.harness, status, limit as i64 + 1],
            |row| {
                let status = row.get::<_, Option<i64>>(3)?.map(|s| Status::from_u8(s.clamp(0, 255) as u8).name());
                Ok(json!({
                    "session": row.get::<_, String>(0)?,
                    "first_seen": row.get::<_, i64>(1)?,
                    "last_seen": row.get::<_, i64>(2)?,
                    "status": status,
                    "harness": row.get::<_, Option<String>>(4)?,
                    "project": row.get::<_, Option<String>>(5)?,
                    "process": row.get::<_, Option<String>>(6)?,
                }))
            },
        )
        .map_err(sql)?;
    let mut sessions: Vec<Value> = rows.collect::<Result<_, _>>().map_err(sql)?;
    let more = sessions.len() > limit;
    sessions.truncate(limit);
    let next = match (more, sessions.last()) {
        (true, Some(last)) => Some(format!("{}:{}", last["last_seen"], last["session"].as_str().unwrap_or_default())),
        _ => None,
    };
    Ok(json!({"v": VERSION, "limit": limit, "sessions": sessions, "next": next}))
}

pub fn list(conn: &Connection, query: &ListQuery) -> Value {
    list_inner(conn, query).unwrap_or_else(error)
}

pub fn whoami_from_env(conn: &Connection, get: impl Fn(&str) -> Option<String>) -> Option<Value> {
    for (name, harness) in SESSION_ENV {
        let Some(session) = get(name).filter(|s| !s.is_empty()) else { continue };
        if let Some(found) = whoami_by_session(conn, &session, harness) {
            return Some(found);
        }
    }
    None
}

pub fn whoami_by_session(conn: &Connection, session: &str, fallback_harness: &str) -> Option<Value> {
    if !session_exists(conn, session).ok()? {
        return None;
    }
    let found = identity(conn, session).ok()?;
    let harness = found["process"]["harness"].as_str().unwrap_or(fallback_harness);
    let model: Option<String> = conn
        .query_row("SELECT model FROM usage WHERE session = ?1 ORDER BY event_at DESC LIMIT 1", [session], |row| row.get(0))
        .optional()
        .ok()?;
    Some(json!({
        "v": VERSION,
        "harness": harness,
        "provider": null,
        "model": model,
        "session": session,
        "parent": null,
        "subagent": null,
    }))
}
