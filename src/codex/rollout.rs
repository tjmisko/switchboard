//! Codex rollout files: finding and scanning them.

use crate::{
    harness::Harness,
    model::agents::AgentKey,
    model::events::{Action, Event, EventKind, Hook},
    model::live::Target,
    scan::Scanner,
    transcript::{epoch, raw_lines, safe_id},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Rollouts {
    cursors: HashMap<PathBuf, u64>,
    sessions: HashMap<AgentKey, String>,
    paths: HashMap<String, PathBuf>,
}

pub fn codex_rollout(base: &Path, session: &str) -> Option<PathBuf> {
    let suffix = format!("-{session}.jsonl");
    let mut stack = vec![base.to_path_buf()];
    let mut seen = 0;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.take(4096).filter_map(Result::ok) {
            seen += 1;
            if seen > 100_000 {
                return None;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                stack.push(path);
            } else if file_type.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.ends_with(&suffix))
            {
                return Some(path);
            }
        }
    }
    None
}

fn codex_event(value: &Value, key: AgentKey, session: &str, at: i64) -> Option<Event> {
    if value["type"] != "event_msg" {
        return None;
    }
    let payload = &value["payload"];
    let action = match payload["type"].as_str()? {
        "task_started" => Action::RunStart,
        "task_complete"
            if crate::codex::limit(&payload["error"]["codexErrorInfo"])
                || crate::codex::limit(&payload["error"]["codex_error_info"]) =>
        {
            Action::RunLimited
        }
        "task_complete" | "turn_aborted" => Action::RunEnd,
        _ => return None,
    };
    Some(Event {
        at: epoch(&value["timestamp"]).unwrap_or(at),
        kind: EventKind::Hook(Hook {
            key: Some(key),
            session: session.into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    })
}

fn records(path: &Path) -> Vec<Value> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
    {
        return Vec::new();
    }
    let mut reader = BufReader::new(file);
    let mut out = Vec::new();
    let mut bytes = Vec::new();
    while let Ok(n) = reader.read_until(b'\n', &mut bytes) {
        if n == 0 || bytes.last() != Some(&b'\n') {
            break;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            out.push(value);
        }
        bytes.clear();
    }
    out
}

impl Scanner {
    pub fn codex_limits(&mut self, base: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Codex) {
            let Some(session) = root.session.as_ref().filter(|id| safe_id(id)) else {
                continue;
            };
            let path = match self.codex.paths.get(session) {
                Some(path) if path.exists() => path.clone(),
                _ => {
                    let Some(path) = codex_rollout(base, session) else {
                        continue;
                    };
                    self.codex.paths.insert(session.clone(), path.clone());
                    path
                }
            };
            let first = self.codex.sessions.get(&root.key) != Some(session);
            if first {
                self.codex.sessions.insert(root.key, session.clone());
            }
            let from = if first {
                0
            } else {
                *self.codex.cursors.get(&path).unwrap_or(&0)
            };
            let mut latest = None;
            let end = raw_lines(&path, from, |value| {
                if let Some(event) = codex_event(&value, root.key, session, at) {
                    latest = Some(event);
                }
            });
            self.codex.cursors.insert(path, end);
            if let Some(event) = latest
                && (!first
                    || matches!(&event.kind, EventKind::Hook(hook) if hook.action == Action::RunLimited))
            {
                out.push(event);
            }
        }
        out
    }

    pub fn codex_names(&self, index: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let roots: Vec<_> = roots
            .iter()
            .filter(|r| r.harness == Harness::Codex && r.session.is_some())
            .collect();
        if roots.is_empty() {
            return Vec::new();
        }
        let mut names = HashMap::new();
        for value in records(index) {
            if let (Some(id), Some(name)) = (value["id"].as_str(), value["thread_name"].as_str()) {
                names.insert(
                    id.to_owned(),
                    name.trim().chars().take(128).collect::<String>(),
                );
            }
        }
        roots
            .into_iter()
            .filter_map(|root| {
                let name = names.get(root.session.as_deref()?)?;
                (!name.is_empty()).then(|| Event {
                    at,
                    kind: EventKind::Named {
                        key: root.key,
                        name: name.clone(),
                    },
                })
            })
            .collect()
    }

    pub fn rollouts(&mut self, index: &Path, base: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = self.codex_names(index, roots, at);
        out.extend(self.codex_limits(base, roots, at));
        out
    }
}
