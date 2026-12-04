//! Claude workflow workers, read from the session directory.

use crate::{model::workflows::Worker, transcript::safe_id};
use serde_json::Value;

pub fn metadata(dir: &std::path::Path, session: &str, workflow: &str, id: &str) -> Worker {
    let meta = std::fs::read(dir.join(format!("agent-{id}.meta.json")))
        .ok()
        .filter(|b| b.len() <= 65536)
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .unwrap_or_default();
    Worker {
        session: session.into(),
        id: id.into(),
        workflow: workflow.into(),
        description: meta["description"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(128)
            .collect(),
        phase: meta["workflowPhase"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(64)
            .collect(),
    }
}

pub fn snapshot(session_dir: &std::path::Path, id: &str) -> Option<Value> {
    let path = session_dir.join("workflows").join(format!("{id}.json"));
    let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
    let journal = session_dir
        .join("subagents/workflows")
        .join(id)
        .join("journal.jsonl");
    if std::fs::metadata(journal)
        .ok()
        .and_then(|m| m.modified().ok())
        .is_some_and(|t| t > modified)
    {
        return None;
    }
    let bytes = std::fs::read(path)
        .ok()
        .filter(|b| b.len() <= 16 * 1024 * 1024)?;
    serde_json::from_slice(&bytes).ok()
}

#[derive(Default)]
pub struct JournalWorker {
    pub label: String,
    pub phase: String,
    pub ended: bool,
}

pub fn journal(dir: &std::path::Path) -> std::collections::HashMap<String, JournalWorker> {
    use std::io::BufRead;
    let mut out: std::collections::HashMap<String, JournalWorker> =
        std::collections::HashMap::new();
    let Ok(file) = std::fs::File::open(dir.join("journal.jsonl")) else {
        return out;
    };
    if file.metadata().is_ok_and(|m| m.len() > 16 * 1024 * 1024) {
        return out;
    }
    for line in std::io::BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = v["agentId"].as_str().filter(|id| safe_id(id)) else {
            continue;
        };
        let worker = out.entry(id.into()).or_default();
        match v["type"].as_str() {
            Some("started") => {
                worker.label = v["label"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(128)
                    .collect();
                worker.phase = v["phase"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(64)
                    .collect();
                worker.ended = false;
            }
            Some("result" | "failed") => worker.ended = true,
            _ => {}
        }
    }
    out
}
