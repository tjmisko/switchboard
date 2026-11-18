use crate::{
    model::events::{Action, Event, EventKind, Hook, Usage},
};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const LINE_LIMIT: usize = 1024 * 1024;

pub fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub fn epoch(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        chrono::DateTime::parse_from_rfc3339(value.as_str()?)
            .ok()
            .map(|t| t.timestamp_millis())
    })
}

fn slim(value: Value) -> Value {
    if value["type"] == "ai-title" {
        return serde_json::json!({"aiTitle": value["aiTitle"], "sessionId": value["sessionId"]});
    }
    let results: Vec<_> = value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| value["type"] == "user" && block["type"] == "tool_result")
        .filter_map(|block| block["tool_use_id"].as_str().filter(|id| safe_id(id)))
        .collect();
    serde_json::json!({"timestamp": value["timestamp"], "tool_results": results, "message": {
        "id": value["message"]["id"], "model": value["message"]["model"],
        "usage": value["message"]["usage"], "stop_reason": value["message"]["stop_reason"]
    }})
}

pub fn tool_results(
    value: &Value,
    key: impl Into<crate::model::agents::AgentKey>,
    session: &str,
    writer: &str,
    at: i64,
) -> Vec<Event> {
    let Some(at) = epoch(&value["timestamp"]).filter(|time| *time >= 0 && *time <= at) else {
        return Vec::new();
    };
    let key = key.into();
    value["tool_results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().filter(|id| safe_id(id)))
        .map(|id| Event {
            at,
            kind: EventKind::Hook(Hook {
                key: Some(key),
                session: session.into(),
                writer: writer.into(),
                correlation: Some(id.into()),
                action: Action::AttentionClear,
                user_input: false,
                label: None,
                tool: None,
                hint: false,
                background: false,
            }),
        })
        .collect()
}

pub fn lines(path: &Path, from: u64, each: impl FnMut(Value)) -> u64 {
    read_lines(path, from, true, each)
}

pub fn raw_lines(path: &Path, from: u64, each: impl FnMut(Value)) -> u64 {
    read_lines(path, from, false, each)
}

fn read_lines(path: &Path, from: u64, slimmed: bool, mut each: impl FnMut(Value)) -> u64 {
    let Ok(file) = File::open(path) else {
        return from;
    };
    let Ok(meta) = file.metadata() else {
        return from;
    };
    if !meta.is_file() {
        return from;
    }
    let len = meta.len();
    let from = if len < from { 0 } else { from };
    if len - from > FILE_LIMIT {
        return len;
    }
    let mut reader = BufReader::new(file);
    if reader.seek(SeekFrom::Start(from)).is_err() {
        return from;
    }
    let mut consumed = 0;
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let Ok(n) = reader.read_until(b'\n', &mut bytes) else {
            break;
        };
        if n == 0 || bytes.last() != Some(&b'\n') {
            break;
        }
        consumed += n as u64;
        if bytes.len() > LINE_LIMIT {
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            each(if slimmed { slim(value) } else { value });
        }
    }
    from + consumed
}

pub fn usage(value: &Value, key: impl Into<crate::model::agents::AgentKey>, session: &str, prefix: &str, at: i64) -> Option<Event> {
    let message = value.get("message")?;
    let id = message.get("id")?.as_str()?;
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let usage = message.get("usage")?;
    if id.is_empty() || id.len() + prefix.len() > 255 || model.len() > 256 {
        return None;
    }
    let tokens = [
        "input_tokens",
        "output_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .map(|k| usage[k].as_u64().unwrap_or(0));
    Some(Event {
        at,
        kind: EventKind::Usage(Usage {
            key: key.into(),
            session: session.into(),
            at: epoch(&value["timestamp"])?,
            message: format!("{prefix}{id}"),
            model: model.into(),
            tokens,
            cost_micros: None,
        }),
    })
}

pub fn agent_transcripts(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .take(4096)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name();
            let id = name
                .to_str()?
                .strip_prefix("agent-")?
                .strip_suffix(".jsonl")?;
            safe_id(id).then(|| (id.to_owned(), e.path()))
        })
        .collect()
}

pub fn agent_label(dir: &Path, id: &str) -> String {
    let Ok(bytes) = std::fs::read(dir.join(format!("agent-{id}.meta.json"))) else {
        return String::new();
    };
    if bytes.len() > 65536 {
        return String::new();
    }
    let Ok(meta) = serde_json::from_slice::<Value>(&bytes) else {
        return String::new();
    };
    meta["agentType"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(128)
        .collect()
}
