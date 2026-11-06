use crate::children::Closed;
use rusqlite::{Connection, OpenFlags, params};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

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
        PRAGMA user_version = 2;",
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

pub fn spawn(path: PathBuf, retry: Duration) -> io::Result<(Sender<Vec<Closed>>, JoinHandle<()>)> {
    let (sender, receiver) = mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("switchboard-history".into())
        .spawn(move || run(&path, receiver, retry))?;
    Ok((sender, thread))
}

fn run(path: &Path, receiver: Receiver<Vec<Closed>>, retry: Duration) {
    lower_priority();
    let mut conn = None;
    let mut pending = HashMap::new();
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
                Ok(batch) => merge(&mut pending, batch),
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        while let Ok(batch) = receiver.try_recv() {
            merge(&mut pending, batch);
        }
        match flush(path, &mut conn, &pending) {
            Ok(()) => {
                pending.clear();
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
                Ok(batch) => merge(&mut pending, batch),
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

fn merge(pending: &mut HashMap<(String, String), Closed>, batch: Vec<Closed>) {
    for child in batch {
        let Some(old) = pending.get_mut(&(child.session.clone(), child.id.clone())) else {
            pending.insert((child.session.clone(), child.id.clone()), child);
            continue;
        };
        old.start = old.start.min(child.start);
        old.end = old.end.max(child.end);
        if !child.label.is_empty() {
            old.label = child.label;
        }
    }
}

fn flush(
    path: &Path,
    conn: &mut Option<Connection>,
    pending: &HashMap<(String, String), Closed>,
) -> rusqlite::Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let mut db = match conn.take() {
        Some(db) => db,
        None => open(path)?,
    };
    let closed: Vec<_> = pending.values().cloned().collect();
    write(&mut db, &closed)?;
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
