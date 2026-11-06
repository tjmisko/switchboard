use chrono::{Local, TimeZone};
use std::{collections::BTreeMap, fs::OpenOptions, io, io::Write, path::Path};

#[derive(Debug, Clone, PartialEq)]
pub struct Closed {
    pub session: String,
    pub id: String,
    pub label: String,
    pub start: i64,
    pub end: i64,
}

pub fn day_of(start: i64) -> String {
    Local
        .timestamp_millis_opt(start)
        .earliest()
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string()
}

pub fn append(dir: &Path, closed: &[Closed]) -> io::Result<()> {
    if closed.is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let mut days: std::collections::BTreeMap<String, Vec<u8>> = Default::default();
    for child in closed {
        let bytes = days.entry(day_of(child.start)).or_default();
        let line = serde_json::json!({
            "session": child.session,
            "id": child.id,
            "label": child.label,
            "start": child.start,
            "end": child.end,
        });
        serde_json::to_writer(&mut *bytes, &line)?;
        bytes.push(b'\n');
    }
    for (day, bytes) in days {
        let path = dir.join(format!("{day}.jsonl"));
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(&bytes)?;
    }
    Ok(())
}

pub fn read(dir: &Path, window_start: i64, window_end: i64) -> Vec<Closed> {
    let mut days = vec![day_of(window_start.saturating_sub(1)), day_of(window_start)];
    days.dedup();
    let mut merged: BTreeMap<(String, String), Closed> = BTreeMap::new();
    for day in days {
        let Ok(text) = std::fs::read_to_string(dir.join(format!("{day}.jsonl"))) else {
            continue;
        };
        for line in text.lines() {
            let Some(child) = parse(line) else {
                continue;
            };
            if child.start >= window_end || child.end <= window_start {
                continue;
            }
            let entry = merged
                .entry((child.session.clone(), child.id.clone()))
                .or_insert_with(|| child.clone());
            entry.start = entry.start.min(child.start);
            entry.end = entry.end.max(child.end);
        }
    }
    merged.into_values().collect()
}

fn parse(line: &str) -> Option<Closed> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    Some(Closed {
        session: value.get("session")?.as_str()?.into(),
        id: value.get("id")?.as_str()?.into(),
        label: value.get("label")?.as_str()?.into(),
        start: value.get("start")?.as_i64()?,
        end: value.get("end")?.as_i64()?,
    })
}
