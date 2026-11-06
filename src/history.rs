use crate::{children::Closed, events::Usage, process::ProcessKey};
use rusqlite::{Connection, OpenFlags, params};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub enum Record {
    Closed(Vec<Closed>),
    Usage { at: i64, usage: Usage },
}

const RETRY_CAP: Duration = Duration::from_secs(60);
const ZONE_CHECK: Duration = Duration::from_secs(60);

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
            PRIMARY KEY (session, message)
        );
        CREATE INDEX IF NOT EXISTS usage_at ON usage (at);
        PRAGMA user_version = 3;",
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

fn sql_count(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

pub fn write_usage(conn: &mut Connection, reports: &[(i64, Usage)]) -> rusqlite::Result<()> {
    if reports.is_empty() {
        return Ok(());
    }
    let tx = conn.transaction()?;
    {
        let mut upsert = tx.prepare_cached(
            "INSERT INTO usage (session, message, event_at, at, pid, starttime, boot, model,
                input, output, cache_read, cache_create, cost_micros)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
            ON CONFLICT (session, message) DO UPDATE SET
                event_at = excluded.event_at, at = excluded.at, pid = excluded.pid,
                starttime = excluded.starttime, boot = excluded.boot, model = excluded.model,
                input = excluded.input, output = excluded.output,
                cache_read = excluded.cache_read, cache_create = excluded.cache_create,
                cost_micros = excluded.cost_micros
            WHERE usage.event_at <= excluded.event_at AND (
                usage.at IS NOT excluded.at OR usage.pid IS NOT excluded.pid
                OR usage.starttime IS NOT excluded.starttime OR usage.boot IS NOT excluded.boot
                OR usage.model IS NOT excluded.model OR usage.input IS NOT excluded.input
                OR usage.output IS NOT excluded.output
                OR usage.cache_read IS NOT excluded.cache_read
                OR usage.cache_create IS NOT excluded.cache_create
                OR usage.cost_micros IS NOT excluded.cost_micros)",
        )?;
        for (event_at, u) in reports {
            upsert.execute(params![
                u.session,
                u.message,
                event_at,
                u.at,
                u.key.pid,
                sql_count(u.key.starttime),
                u.key.boot.to_le_bytes().to_vec(),
                u.model,
                sql_count(u.tokens[0]),
                sql_count(u.tokens[1]),
                sql_count(u.tokens[2]),
                sql_count(u.tokens[3]),
                u.cost_micros.map(sql_count),
            ])?;
        }
    }
    tx.commit()
}

pub fn read_usage(
    conn: &Connection,
    window_start: i64,
    window_end: i64,
) -> rusqlite::Result<Vec<Usage>> {
    let mut select = conn.prepare_cached(
        "SELECT session, message, at, pid, starttime, boot, model,
            input, output, cache_read, cache_create, cost_micros FROM usage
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
                at: row.get(2)?,
                key: ProcessKey {
                    pid: row.get(3)?,
                    starttime: count(4)?,
                    boot: u128::from_le_bytes(boot.try_into().unwrap_or([0; 16])),
                },
                model: row.get(6)?,
                tokens: [count(7)?, count(8)?, count(9)?, count(10)?],
                cost_micros: row.get::<_, Option<i64>>(11)?.map(|n| n.max(0) as u64),
            })
        })?
        .collect()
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

pub fn spawn(path: PathBuf, retry: Duration) -> io::Result<(Sender<Record>, JoinHandle<()>)> {
    let (sender, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("switchboard-history".into())
        .spawn(move || run(&path, receiver, retry))?;
    Ok((sender, thread))
}

fn run(path: &Path, receiver: Receiver<Record>, retry: Duration) {
    lower_priority();
    let mut conn = None;
    let mut pending = Pending::default();
    let mut delay = retry;
    let mut zone_checked = Instant::now();
    check_zone(path, &mut conn);
    loop {
        if zone_checked.elapsed() >= ZONE_CHECK {
            zone_checked = Instant::now();
            check_zone(path, &mut conn);
        }
        if pending.is_empty() {
            let wait = ZONE_CHECK.saturating_sub(zone_checked.elapsed());
            match receiver.recv_timeout(wait) {
                Ok(record) => pending.merge(record),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        while let Ok(record) = receiver.try_recv() {
            pending.merge(record);
        }
        match flush(path, &mut conn, &pending) {
            Ok(()) => {
                pending = Pending::default();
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
                    if let Err(error) = flush(path, &mut conn, &pending) {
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
    children: HashMap<(String, String), Closed>,
    usage: HashMap<(String, String), (i64, Usage)>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.children.is_empty() && self.usage.is_empty()
    }

    fn merge(&mut self, record: Record) {
        match record {
            Record::Closed(batch) => self.merge_children(batch),
            Record::Usage { at, usage } => self.merge_usage(at, usage),
        }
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
            let Some(old) = self
                .children
                .get_mut(&(child.session.clone(), child.id.clone()))
            else {
                self.children
                    .insert((child.session.clone(), child.id.clone()), child);
                continue;
            };
            old.start = old.start.min(child.start);
            old.end = old.end.max(child.end);
            if !child.label.is_empty() {
                old.label = child.label;
            }
        }
    }
}

fn flush(path: &Path, conn: &mut Option<Connection>, pending: &Pending) -> rusqlite::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let mut db = match conn.take() {
        Some(db) => db,
        None => open(path)?,
    };
    let closed: Vec<_> = pending.children.values().cloned().collect();
    write(&mut db, &closed)?;
    let reports: Vec<_> = pending.usage.values().cloned().collect();
    write_usage(&mut db, &reports)?;
    *conn = Some(db);
    Ok(())
}

#[cfg(target_os = "linux")]
fn lower_priority() {
    if let Err(error) = rustix::process::setpriority_process(Some(rustix::thread::gettid()), 19) {
        eprintln!("switchboard: history writer priority unchanged: {error}");
    }
}

#[cfg(not(target_os = "linux"))]
fn lower_priority() {}
