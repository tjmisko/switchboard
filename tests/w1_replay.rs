#![cfg(feature = "history")]
use rusqlite::{Connection, OpenFlags, params};
use std::io::Write as _;
use std::path::PathBuf;
use switchboard::{model::events::Event, model::switchboard::Switchboard, wire};

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap())
}

// Replays each agent's journal rows one event at a time and writes its status timeline as
// JSON lines to the path in ~/.cache/switchboard-w1/job.txt. Reads a copy under ~/.cache/switchboard-w1, never the live file.
#[test]
#[ignore]
fn should_dump_status_timelines_when_a_journal_copy_exists() {
    let db = home().join(".cache/switchboard-w1/h.sqlite");
    let Ok(job) = std::fs::read_to_string(home().join(".cache/switchboard-w1/job.txt")) else {
        return;
    };
    let mut words = job.split_whitespace();
    let Some(out) = words.next().map(str::to_owned) else {
        return;
    };
    if !db.exists() {
        return;
    }
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let floor: i64 = words
        .next()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            conn.query_row("SELECT min(at) FROM events WHERE kind = 19", [], |r| {
                r.get(0)
            })
            .unwrap()
        });
    let keys: Vec<(Vec<u8>, i64, i64)> = conn
        .prepare("SELECT key, min(at), max(at) FROM events WHERE key IS NOT NULL GROUP BY key HAVING min(at) >= ?1 ORDER BY min(at)")
        .unwrap()
        .query_map(params![floor], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut file = std::fs::File::create(out).unwrap();
    for (key, first, last) in keys {
        let mut rows: Vec<(i64, Vec<u8>)> = conn
            .prepare("SELECT seq, bytes FROM events WHERE key = ?1 ORDER BY seq")
            .unwrap()
            .query_map(params![key], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let ticks: Vec<(i64, Vec<u8>)> = conn
            .prepare("SELECT seq, bytes FROM events WHERE key IS NULL AND kind = 4 AND at BETWEEN ?1 AND ?2 ORDER BY seq")
            .unwrap()
            .query_map(params![first, last], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        rows.extend(ticks);
        rows.sort_unstable_by_key(|(seq, _)| *seq);
        let events: Vec<Event> = rows
            .iter()
            .filter_map(|(_, bytes)| wire::decode(bytes).ok())
            .collect();
        if events.is_empty() {
            continue;
        }
        let mut board = Switchboard::new();
        let mut label = String::new();
        let mut segments: Vec<(i64, String, bool)> = Vec::new();
        let mut end = 0;
        for event in events {
            let at = event.at;
            end = end.max(at);
            board.apply(event);
            let Some(agent) = board.agents().last() else {
                continue;
            };
            if label.is_empty() {
                label = format!(
                    "pid {} {} {}",
                    agent.process().map_or(0, |p| p.pid),
                    agent.harness.name(),
                    agent
                        .session
                        .as_deref()
                        .unwrap_or("none")
                        .chars()
                        .take(8)
                        .collect::<String>()
                );
            }
            let status = agent.spans.status().name().to_owned();
            let child = agent
                .spans
                .activity
                .iter()
                .any(|s| !s.writer.is_empty() && s.end.is_none());
            if segments
                .last()
                .is_some_and(|(_, s, c)| *s == status && *c == child)
            {
                continue;
            }
            segments.push((at, status, child));
        }
        let line = serde_json::json!({"label": label, "harness": label.split(' ').nth(2), "end": end, "segments": segments});
        writeln!(file, "{line}").unwrap();
    }
}
