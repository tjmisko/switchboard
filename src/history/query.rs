//! Read-only session status history reader for `switchboard query` and `/api/query/`.

use crate::{
    Harness,
    model::{events::Usage, status::Status},
    pricing::{self, Catalog, Source},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub const VERSION: u32 = 2;
pub const V1: u32 = 1;
pub const OLDEST_SCHEMA: i64 = 11;
pub const DEFAULT_LIMIT: usize = 50;
pub const MAX_LIMIT: usize = 1000;

pub fn error(message: impl Into<String>) -> Value {
    error_as(VERSION, message)
}

pub fn error_as(v: u32, message: impl Into<String>) -> Value {
    json!({"v": v, "error": message.into()})
}

pub fn is_error(value: &Value) -> bool {
    value.get("error").is_some()
}

pub fn open_read_only(path: &Path) -> Result<Connection, String> {
    open_read_only_within(path, Duration::from_millis(250))
}

pub fn open_read_only_within(path: &Path, busy: Duration) -> Result<Connection, String> {
    if !path.exists() {
        return Err(format!("history database not found at {}", path.display()));
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = Connection::open_with_flags(path, flags)
        .map_err(|e| format!("cannot open history database: {e}"))?;
    let mut waiting_since = Instant::now();
    conn.busy_handler(Some(move |count: i32| {
        if count == 0 {
            waiting_since = Instant::now();
        }
        let remaining = busy.saturating_sub(waiting_since.elapsed());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(5)));
        true
    }))
    .map_err(|e| format!("cannot open history database: {e}"))?;
    check_schema(&conn)?;
    Ok(conn)
}

pub fn check_schema(conn: &Connection) -> Result<(), String> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .map_err(|e| format!("cannot read history database: {e}"))?;
    let newest = super::sqlite::SCHEMA_VERSION;
    if version > newest {
        return Err(format!(
            "history schema v{version} is newer than this binary understands (v{newest}); upgrade Switchboard"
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
        None => Ok(Target::Process {
            pid,
            starttime: None,
        }),
        Some(tail) => {
            let starttime = tail
                .parse::<u64>()
                .ok()
                .and_then(|n| i64::try_from(n).ok())
                .ok_or_else(bad)?;
            Ok(Target::Process {
                pid,
                starttime: Some(starttime),
            })
        }
    }
}

fn session_exists(conn: &Connection, session: &str, v: u32) -> rusqlite::Result<bool> {
    if v >= 2 {
        let known: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM harness_sessions WHERE session = ?1)
                OR EXISTS(SELECT 1 FROM bindings WHERE session = ?1)",
            [session],
            |row| row.get(0),
        )?;
        if known {
            return Ok(true);
        }
    }
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM runs WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM harness_processes WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM usage WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM tool_calls WHERE session = ?1)
            OR EXISTS(SELECT 1 FROM subagents WHERE session = ?1)",
        [session],
        |row| row.get(0),
    )
}

type ProcessRow = (i64, i64, Vec<u8>);

fn process_value(conn: &Connection, key: &ProcessRow, v: u32) -> rusqlite::Result<Value> {
    let mut process = process_base(conn, key)?;
    if v >= 2 {
        let (cwd, parent) = conn
            .query_row(
                "SELECT cwd, parent_pid, parent_starttime, parent_boot FROM harness_processes
                WHERE pid = ?1 AND starttime = ?2 AND boot = ?3",
                params![key.0, key.1, key.2],
                |row| {
                    let parent = match (
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<Vec<u8>>>(3)?,
                    ) {
                        (Some(pid), Some(starttime), Some(boot)) => {
                            Some(json!({"pid": pid, "starttime": starttime, "boot": hex(&boot)}))
                        }
                        _ => None,
                    };
                    Ok((row.get::<_, Option<String>>(0)?, parent))
                },
            )
            .optional()?
            .unwrap_or((None, None));
        let fields = process.as_object_mut().unwrap();
        fields.insert("cwd".into(), json!(cwd));
        fields.insert("parent".into(), json!(parent));
    }
    Ok(process)
}

fn process_base(conn: &Connection, key: &ProcessRow) -> rusqlite::Result<Value> {
    let agent = conn
        .query_row(
            "SELECT harness, project, title, observed_at, ended_at FROM harness_processes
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

fn process_sessions(conn: &Connection, key: &ProcessRow, v: u32) -> rusqlite::Result<Vec<Value>> {
    if v >= 2 {
        let mut stmt = conn.prepare(
            "SELECT session, min(start), CASE WHEN sum(end IS NULL) > 0 THEN NULL ELSE max(end) END FROM bindings
            WHERE pid = ?1 AND starttime = ?2 AND boot = ?3 AND session != ''
            GROUP BY session ORDER BY max(coalesce(end, 9223372036854775807)), min(start), session",
        )?;
        let bound: Vec<Value> = stmt
            .query_map(params![key.0, key.1, key.2], |row| {
                Ok(json!({"session": row.get::<_, String>(0)?, "first_start": row.get::<_, i64>(1)?, "last_end": row.get::<_, Option<i64>>(2)?}))
            })?
            .collect::<Result<_, _>>()?;
        if !bound.is_empty() {
            return Ok(bound);
        }
    }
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

fn latest_process(
    conn: &Connection,
    session: &str,
    v: u32,
) -> rusqlite::Result<Option<ProcessRow>> {
    if v >= 2 {
        let by_binding = conn
            .query_row(
                "SELECT pid, starttime, boot FROM bindings WHERE session = ?1
                ORDER BY coalesce(end, 9223372036854775807) DESC, start DESC LIMIT 1",
                [session],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if by_binding.is_some() {
            return Ok(by_binding);
        }
    }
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
        "SELECT pid, starttime, boot FROM harness_processes WHERE session = ?1 ORDER BY observed_at DESC LIMIT 1",
        [session],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
}

fn session_fields(conn: &Connection, session: &str, process: &Value) -> rusqlite::Result<Value> {
    let row = conn
        .query_row(
            "SELECT harness, provider, model, parent_session, parent_kind FROM harness_sessions WHERE session = ?1",
            [session],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()?;
    let (harness, provider, model, parent_session, parent_kind) = match row {
        Some((harness, provider, model, parent_session, parent_kind)) => {
            (Some(harness), provider, model, parent_session, parent_kind)
        }
        None => (None, None, None, None, None),
    };
    let harness = harness.or_else(|| process["harness"].as_str().map(String::from));
    let parent = parent_session.map(|s| json!({"session": s, "kind": parent_kind}));
    Ok(
        json!({"harness": harness, "provider": provider, "model": model, "parent": parent, "cwd": process["cwd"]}),
    )
}

fn identity(conn: &Connection, session: &str, v: u32) -> rusqlite::Result<Value> {
    let process = latest_process(conn, session, v)?;
    let sessions = match &process {
        Some(key) => process_sessions(conn, key, v)?,
        None => Vec::new(),
    };
    let process = match &process {
        Some(key) => process_value(conn, key, v)?,
        None => Value::Null,
    };
    let mut value = json!({"v": v, "found": true, "session": session, "sessions": sessions, "process": process});
    if v >= 2 {
        let fields = session_fields(conn, session, &value["process"])?;
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
    }
    Ok(value)
}

fn not_found(target: &str, v: u32) -> Value {
    json!({"v": v, "found": false, "query": target})
}

fn lookup_inner(conn: &Connection, target: &str, v: u32) -> Result<Value, String> {
    let sql = |e: rusqlite::Error| format!("history query failed: {e}");
    match parse_target(target)? {
        Target::Session(session) => {
            if !session_exists(conn, &session, v).map_err(sql)? {
                return Ok(not_found(target, v));
            }
            identity(conn, &session, v).map_err(sql)
        }
        Target::Process { pid, starttime } => {
            let bindings_arm = if v >= 2 {
                "UNION ALL
                        SELECT pid, starttime, boot, max(coalesce(end, start)) FROM bindings
                        WHERE pid = ?1 AND (?2 IS NULL OR starttime = ?2)
                        GROUP BY pid, starttime, boot"
            } else {
                ""
            };
            let key: Option<ProcessRow> = conn
                .query_row(
                    &format!(
                        "SELECT pid, starttime, boot FROM (
                        SELECT pid, starttime, boot, max(end) AS seen FROM runs
                        WHERE pid = ?1 AND (?2 IS NULL OR starttime = ?2)
                        GROUP BY pid, starttime, boot
                        UNION ALL
                        SELECT pid, starttime, boot, observed_at FROM harness_processes
                        WHERE pid = ?1 AND (?2 IS NULL OR starttime = ?2)
                        {bindings_arm}
                    ) ORDER BY seen DESC LIMIT 1"
                    ),
                    params![pid, starttime],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()
                .map_err(sql)?;
            let Some(key) = key else {
                return Ok(not_found(target, v));
            };
            let sessions = process_sessions(conn, &key, v).map_err(sql)?;
            let latest = sessions
                .last()
                .and_then(|s| s["session"].as_str().map(String::from));
            let latest = match latest {
                Some(latest) => Some(latest),
                None => conn
                    .query_row(
                        "SELECT session FROM harness_processes WHERE pid = ?1 AND starttime = ?2 AND boot = ?3",
                        params![key.0, key.1, key.2],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .optional()
                    .map_err(sql)?
                    .flatten(),
            };
            let process = process_value(conn, &key, v).map_err(sql)?;
            let mut value = json!({"v": v, "found": true, "session": latest, "sessions": sessions, "process": process});
            if v >= 2 {
                let session = latest.as_deref().unwrap_or_default();
                let fields = session_fields(conn, session, &value["process"]).map_err(sql)?;
                value
                    .as_object_mut()
                    .unwrap()
                    .extend(fields.as_object().unwrap().clone());
            }
            Ok(value)
        }
    }
}

pub fn lookup(conn: &Connection, target: &str) -> Value {
    lookup_as(conn, target, VERSION)
}

pub fn lookup_as(conn: &Connection, target: &str, v: u32) -> Value {
    lookup_inner(conn, target, v).unwrap_or_else(|e| error_as(v, e))
}

fn usage_value(
    conn: &Connection,
    session: &str,
    prices: Option<&Catalog>,
    v: u32,
    session_provider: Option<&str>,
) -> rusqlite::Result<Value> {
    let mut stmt = conn.prepare(
        "SELECT model, input, output, cache_read, cache_create, cost_micros, provider FROM usage
        WHERE session = ?1 ORDER BY model, provider",
    )?;
    let rows = stmt.query_map([session], |row| {
        Ok((
            row.get::<_, String>(0)?,
            [row.get::<_, i64>(1)?, row.get(2)?, row.get(3)?, row.get(4)?],
            row.get::<_, Option<i64>>(5)?,
            row.get::<_, Option<String>>(6)?,
        ))
    })?;
    struct Sum {
        model: String,
        provider: Option<String>,
        messages: i64,
        tokens: [i64; 4],
        micros: i64,
        priced: i64,
        reported: i64,
    }
    let mut sums: Vec<Sum> = Vec::new();
    for row in rows {
        let (model, tokens, cost, provider) = row?;
        let provider = if v >= 2 { provider } else { None };
        if sums
            .last()
            .is_none_or(|s| s.model != model || s.provider != provider)
        {
            sums.push(Sum {
                model: model.clone(),
                provider: provider.clone(),
                messages: 0,
                tokens: [0; 4],
                micros: 0,
                priced: 0,
                reported: 0,
            });
        }
        let sum = sums.last_mut().unwrap();
        let report = Usage {
            at: 0,
            key: crate::process::ProcessKey {
                pid: 0,
                starttime: 0,
                boot: 0,
            }
            .into(),
            session: session.into(),
            message: String::new(),
            child: None,
            model,
            provider,
            tokens: tokens.map(|t| t.max(0) as u64),
            cost_micros: cost.map(|c| c.max(0) as u64),
        };
        let estimate = pricing::estimate(prices, &report, session_provider);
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
            let mut model = json!({
                "model": s.model,
                "messages": s.messages,
                "input": s.tokens[0],
                "output": s.tokens[1],
                "cache_read": s.tokens[2],
                "cache_create": s.tokens[3],
                "cost_micros": (s.priced > 0).then_some(s.micros),
                "cost_complete": s.priced == s.messages,
                "reported_messages": s.reported,
            });
            if v >= 2 {
                model["provider"] = json!(s.provider);
            }
            model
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

fn grouped(
    conn: &Connection,
    sql: &str,
    session: &str,
    name: &str,
) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(sql)?;
    stmt.query_map([session], |row| {
        Ok(json!({name: row.get::<_, String>(0)?, "count": row.get::<_, i64>(1)?, "ms": row.get::<_, i64>(2)?}))
    })?
    .collect()
}

fn tools_value(conn: &Connection, session: &str) -> rusqlite::Result<Value> {
    let totals = |table: &str| -> rusqlite::Result<(i64, i64)> {
        conn.query_row(
            &format!(
                "SELECT count(*), coalesce(sum(end - start), 0) FROM {table} WHERE session = ?1"
            ),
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
    let mut stmt = conn.prepare(
        "SELECT id, type, start, end FROM subagents WHERE session = ?1 ORDER BY start, id",
    )?;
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

fn session_stats_inner(
    conn: &Connection,
    session: &str,
    prices: Option<&Catalog>,
    v: u32,
) -> Result<Value, String> {
    let sql = |e: rusqlite::Error| format!("history query failed: {e}");
    if session.is_empty() {
        return Err("empty session argument".into());
    }
    if !session_exists(conn, session, v).map_err(sql)? {
        return Ok(not_found(session, v));
    }
    let mut value = identity(conn, session, v).map_err(sql)?;
    let session_provider = value["provider"].as_str().map(String::from);
    let fields = [
        (
            "usage",
            usage_value(conn, session, prices, v, session_provider.as_deref()),
        ),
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
    session_stats_as(conn, session, prices, VERSION)
}

pub fn session_stats_as(
    conn: &Connection,
    session: &str,
    prices: Option<&Catalog>,
    v: u32,
) -> Value {
    session_stats_inner(conn, session, prices, v).unwrap_or_else(|e| error_as(v, e))
}

pub fn session_stats_cached(conn: &Connection, session: &str) -> Value {
    session_stats_cached_as(conn, session, VERSION)
}

pub fn session_stats_cached_as(conn: &Connection, session: &str, v: u32) -> Value {
    session_stats_with(conn, session, &pricing::settings(), v)
}

pub fn session_stats_with(
    conn: &Connection,
    session: &str,
    settings: &pricing::Settings,
    v: u32,
) -> Value {
    if !settings.off {
        let prices = pricing::load_cached(&pricing::cache_path());
        return session_stats_as(conn, session, prices.as_ref(), v);
    }
    let mut value = session_stats_as(conn, session, None, v);
    let Some(usage) = value.get_mut("usage") else {
        return value;
    };
    let strip = |object: &mut Value| {
        if let Some(object) = object.as_object_mut() {
            for key in ["cost_micros", "cost_complete", "reported_messages"] {
                object.remove(key);
            }
        }
    };
    if let Some(models) = usage.get_mut("models").and_then(Value::as_array_mut) {
        models.iter_mut().for_each(strip);
    }
    strip(usage);
    value
}

#[derive(Default, Clone, Debug)]
pub struct ListQuery {
    pub project: Option<String>,
    pub harness: Option<String>,
    pub provider: Option<String>,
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

fn list_inner(conn: &Connection, query: &ListQuery, v: u32) -> Result<Value, String> {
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
        .prepare(if v >= 2 { LIST_SQL_V2 } else { LIST_SQL_V1 })
        .map_err(sql)?;
    let map_row = |row: &rusqlite::Row| -> rusqlite::Result<Value> {
        let status = row
            .get::<_, Option<i64>>(3)?
            .map(|s| Status::from_u8(s.clamp(0, 255) as u8).name());
        let mut item = json!({
            "session": row.get::<_, String>(0)?,
            "first_seen": row.get::<_, i64>(1)?,
            "last_seen": row.get::<_, i64>(2)?,
            "status": status,
            "harness": row.get::<_, Option<String>>(4)?,
            "project": row.get::<_, Option<String>>(5)?,
            "process": row.get::<_, Option<String>>(6)?,
        });
        if v >= 2 {
            let kind = row.get::<_, Option<String>>(10)?;
            let parent = row
                .get::<_, Option<String>>(9)?
                .map(|session| json!({"session": session, "kind": kind}));
            item["provider"] = json!(row.get::<_, Option<String>>(7)?);
            item["model"] = json!(row.get::<_, Option<String>>(8)?);
            item["parent"] = json!(parent);
            item["cwd"] = json!(row.get::<_, Option<String>>(11)?);
        }
        Ok(item)
    };
    let top = limit as i64 + 1;
    let rows = if v >= 2 {
        stmt.query_map(
            params![
                query.since,
                query.until,
                after_seen,
                after_session,
                query.project,
                query.harness,
                status,
                top,
                query.provider
            ],
            map_row,
        )
    } else {
        stmt.query_map(
            params![
                query.since,
                query.until,
                after_seen,
                after_session,
                query.project,
                query.harness,
                status,
                top
            ],
            map_row,
        )
    }
    .map_err(sql)?;
    let mut sessions: Vec<Value> = rows.collect::<Result<_, _>>().map_err(sql)?;
    let more = sessions.len() > limit;
    sessions.truncate(limit);
    let next = match (more, sessions.last()) {
        (true, Some(last)) => Some(format!(
            "{}:{}",
            last["last_seen"],
            last["session"].as_str().unwrap_or_default()
        )),
        _ => None,
    };
    Ok(json!({"v": v, "limit": limit, "sessions": sessions, "next": next}))
}

pub fn list(conn: &Connection, query: &ListQuery) -> Value {
    list_as(conn, query, VERSION)
}

pub fn list_as(conn: &Connection, query: &ListQuery, v: u32) -> Value {
    list_inner(conn, query, v).unwrap_or_else(|e| error_as(v, e))
}

const LIST_SQL_V1: &str = "WITH l AS (
                SELECT session, pid, starttime, boot, status,
                    min(start) OVER w AS first_seen, max(end) OVER w AS last_seen,
                    row_number() OVER (PARTITION BY session ORDER BY end DESC, start DESC) AS rn
                FROM runs WHERE session != ''
                WINDOW w AS (PARTITION BY session)
            ), t AS (
                SELECT l.session, l.first_seen, l.last_seen, l.status, a.harness, a.project,
                    l.pid || ':' || l.starttime || ':' || hex(l.boot) AS process
                FROM l LEFT JOIN harness_processes a ON a.pid = l.pid AND a.starttime = l.starttime AND a.boot = l.boot
                WHERE l.rn = 1
                    AND (?1 IS NULL OR l.last_seen >= ?1) AND (?2 IS NULL OR l.first_seen <= ?2)
                    AND (?3 IS NULL OR (l.last_seen, l.session) < (?3, ?4))
            )
            SELECT session, first_seen, last_seen, status, harness, project, process FROM t
            WHERE (?5 IS NULL OR project = ?5) AND (?6 IS NULL OR harness = ?6) AND (?7 IS NULL OR status = ?7)
            ORDER BY last_seen DESC, session DESC LIMIT ?8";

const LIST_SQL_V2: &str = "WITH l AS (
                SELECT session, pid, starttime, boot, status,
                    min(start) OVER w AS first_seen, max(end) OVER w AS last_seen,
                    row_number() OVER (PARTITION BY session ORDER BY end DESC, start DESC) AS rn
                FROM runs WHERE session != ''
                WINDOW w AS (PARTITION BY session)
            ), t AS (
                SELECT l.session, l.first_seen, l.last_seen, l.status,
                    coalesce(s.harness, a.harness) AS harness, coalesce(a.project, s.project) AS project,
                    l.pid || ':' || l.starttime || ':' || hex(l.boot) AS process,
                    s.provider, s.model, s.parent_session, s.parent_kind, a.cwd
                FROM l
                LEFT JOIN harness_processes a ON a.pid = l.pid AND a.starttime = l.starttime AND a.boot = l.boot
                LEFT JOIN harness_sessions s ON s.session = l.session
                WHERE l.rn = 1
                    AND (?1 IS NULL OR l.last_seen >= ?1) AND (?2 IS NULL OR l.first_seen <= ?2)
                    AND (?3 IS NULL OR (l.last_seen, l.session) < (?3, ?4))
            )
            SELECT session, first_seen, last_seen, status, harness, project, process,
                provider, model, parent_session, parent_kind, cwd FROM t
            WHERE (?5 IS NULL OR project = ?5) AND (?6 IS NULL OR harness = ?6) AND (?7 IS NULL OR status = ?7)
                AND (?9 IS NULL OR provider = ?9)
            ORDER BY last_seen DESC, session DESC LIMIT ?8";

pub fn whoami_from_env(conn: &Connection, get: impl Fn(&str) -> Option<String>) -> Option<Value> {
    for (name, harness) in Harness::session_envs() {
        let Some(session) = get(name).filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(found) = whoami_by_session(conn, &session, harness.process_name()) {
            return Some(found);
        }
    }
    None
}

pub fn whoami_by_session(
    conn: &Connection,
    session: &str,
    fallback_harness: &str,
) -> Option<Value> {
    if !session_exists(conn, session, V1).ok()? {
        return None;
    }
    let found = identity(conn, session, V1).ok()?;
    let harness = found["process"]["harness"]
        .as_str()
        .unwrap_or(fallback_harness);
    let model: Option<String> = conn
        .query_row(
            "SELECT model FROM usage WHERE session = ?1 ORDER BY event_at DESC LIMIT 1",
            [session],
            |row| row.get(0),
        )
        .optional()
        .ok()?;
    Some(json!({
        "v": V1,
        "harness": harness,
        "provider": null,
        "model": model,
        "session": session,
        "parent": null,
        "subagent": null,
    }))
}
