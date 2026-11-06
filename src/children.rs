use chrono::{Local, TimeZone};
use std::{fs::OpenOptions, io, io::Write, path::Path};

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
