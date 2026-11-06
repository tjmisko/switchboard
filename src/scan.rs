use crate::{
    events::{ChildObservation, Event, EventKind, Usage},
    harness::Harness,
    live::{LiveView, Target},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::{Notify, mpsc, watch};

#[derive(Default)]
pub struct Scanner {
    stamps: HashMap<(crate::process::ProcessKey, PathBuf), (u64, SystemTime)>,
    titles: HashMap<crate::process::ProcessKey, String>,
    runs: HashMap<(crate::process::ProcessKey, String), Run>,
    dead: HashMap<(crate::process::ProcessKey, String), (Option<SystemTime>, Option<SystemTime>)>,
}

const CHILD_EXPIRY_MS: i64 = 120_000;

struct Run {
    start: i64,
    last_activity: i64,
    label: String,
}

fn millis(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::symlink_metadata(path).ok()?.modified().ok()
}

fn project_dir(base: &Path, root: &Target, session: &str) -> Option<PathBuf> {
    let cwd = root.cwd.as_ref()?;
    let encoded: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let project = base.join(encoded);
    if project.join(format!("{session}.jsonl")).exists() || project.join(session).exists() {
        return Some(project);
    }
    let dirs = std::fs::read_dir(base).ok()?;
    dirs.take(512)
        .filter_map(Result::ok)
        .find(|d| {
            d.file_type().is_ok_and(|t| t.is_dir())
                && (d.path().join(format!("{session}.jsonl")).is_file()
                    || d.path().join(session).is_dir())
        })
        .map(|d| d.path())
}

fn workflow_label(scripts: &Path, run: &str) -> String {
    let suffix = format!("-{run}.js");
    let Ok(entries) = std::fs::read_dir(scripts) else {
        return "workflow".into();
    };
    entries
        .take(4096)
        .filter_map(Result::ok)
        .find_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?.strip_suffix(&suffix)?;
            let name: String = name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                .take(128)
                .collect();
            (!name.is_empty()).then_some(name)
        })
        .unwrap_or_else(|| "workflow".into())
}

fn newest_agent_transcript(dir: &Path) -> Option<SystemTime> {
    let entries = std::fs::read_dir(dir).ok()?;
    entries
        .take(4096)
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name();
            name.to_str()
                .is_some_and(|n| n.starts_with("agent-") && n.ends_with(".jsonl"))
        })
        .filter_map(|e| modified(&e.path()))
        .max()
}

fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

fn epoch(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        chrono::DateTime::parse_from_rfc3339(value.as_str()?)
            .ok()
            .map(|t| t.timestamp_millis())
    })
}

fn lines(path: &Path) -> Vec<Value> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 64 * 1024 * 1024)
    {
        return Vec::new();
    }
    let mut reader = BufReader::new(file);
    let mut out = Vec::new();
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let Ok(n) = reader.read_until(b'\n', &mut bytes) else {
            break;
        };
        if n == 0 || bytes.last() != Some(&b'\n') {
            break;
        }
        if bytes.len() > 1024 * 1024 {
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            if value["type"] == "ai-title" {
                out.push(serde_json::json!({"aiTitle": value["aiTitle"], "sessionId": value["sessionId"]}));
                continue;
            }
            out.push(serde_json::json!({"timestamp": value["timestamp"], "message": {
                "id": value["message"]["id"], "model": value["message"]["model"],
                "usage": value["message"]["usage"], "stop_reason": value["message"]["stop_reason"]
            }}));
        }
    }
    out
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

fn usage(value: &Value, root: &Target, prefix: &str, at: i64) -> Option<Event> {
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
            key: root.key,
            session: root.session.clone()?,
            at: epoch(&value["timestamp"])?,
            message: format!("{prefix}{id}"),
            model: model.into(),
            tokens,
            cost_micros: None,
        }),
    })
}

fn session_name(path: &Path, root: &Target) -> Option<String> {
    let bytes = std::fs::read(path).ok().filter(|b| b.len() <= 65536)?;
    let record: Value = serde_json::from_slice(&bytes).ok()?;
    if record["pid"].as_i64() != Some(root.key.pid as i64)
        || record["procStart"].as_str() != Some(&root.key.starttime.to_string())
    {
        return None;
    }
    if let Some(session) = &root.session
        && record["sessionId"].as_str() != Some(session)
    {
        return None;
    }
    if record["nameSource"] == "derived" {
        return None;
    }
    let name: String = record["name"].as_str()?.trim().chars().take(128).collect();
    (!name.is_empty()).then_some(name)
}

impl Scanner {
    fn changed(&mut self, key: crate::process::ProcessKey, path: &Path) -> bool {
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return false;
        };
        if !meta.is_file() || meta.len() > 64 * 1024 * 1024 {
            return false;
        }
        let Ok(time) = meta.modified() else {
            return false;
        };
        let stamp = (meta.len(), time);
        if self.stamps.get(&(key, path.into())) == Some(&stamp) {
            return false;
        }
        if self.stamps.len() >= 8192 {
            self.stamps.clear();
        }
        self.stamps.insert((key, path.into()), stamp);
        true
    }

    pub fn names(&self, dir: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Claude) {
            let path = dir.join(format!("{}.json", root.key.pid));
            let Some(name) =
                session_name(&path, root).or_else(|| self.titles.get(&root.key).cloned())
            else {
                continue;
            };
            out.push(Event {
                at,
                kind: EventKind::Named {
                    key: root.key,
                    name,
                },
            });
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

    pub fn workflows(&mut self, base: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Claude) {
            let Some(session) = root.session.as_ref().filter(|id| safe_id(id)) else {
                continue;
            };
            let Some(project) = project_dir(base, root, session) else {
                continue;
            };
            let session_dir = project.join(session);
            let Ok(entries) = std::fs::read_dir(session_dir.join("subagents/workflows")) else {
                continue;
            };
            for entry in entries.take(512).filter_map(Result::ok) {
                if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let name = entry.file_name();
                let Some(run) = name.to_str().filter(|n| n.starts_with("wf_") && safe_id(n)) else {
                    continue;
                };
                let run_dir = entry.path();
                let id = (root.key, run.to_owned());
                let snapshot = modified(&session_dir.join("workflows").join(format!("{run}.json")));
                let journal = modified(&run_dir.join("journal.jsonl"));
                let floor = journal.or_else(|| modified(&run_dir));
                if let Some(snapshot) = snapshot
                    && floor.is_none_or(|f| snapshot >= f)
                {
                    let Some(open) = self.runs.remove(&id) else {
                        continue;
                    };
                    out.push(Event {
                        at,
                        kind: EventKind::ChildObserved(ChildObservation {
                            key: root.key,
                            session: session.clone(),
                            id: run.into(),
                            label: open.label,
                            start: open.start,
                            last_activity: millis(snapshot),
                            end: Some(millis(snapshot)),
                        }),
                    });
                    continue;
                }
                let run_dir_time = modified(&run_dir);
                if !self.runs.contains_key(&id)
                    && self.dead.get(&id) == Some(&(journal, run_dir_time))
                {
                    continue;
                }
                let newest = newest_agent_transcript(&run_dir);
                let Some(activity) = journal.into_iter().chain(newest).max().or(floor) else {
                    continue;
                };
                let last_activity = millis(activity);
                let known = self.runs.get(&id);
                if known.is_some_and(|r| r.last_activity == last_activity) {
                    continue;
                }
                if known.is_none() && at - last_activity > CHILD_EXPIRY_MS {
                    if self.dead.len() >= 8192 {
                        self.dead.clear();
                    }
                    self.dead.insert(id, (journal, run_dir_time));
                    continue;
                }
                self.dead.remove(&id);
                let label = match known {
                    Some(r) => r.label.clone(),
                    None => workflow_label(&session_dir.join("workflows/scripts"), run),
                };
                let start = known.map_or_else(
                    || millis(journal.or_else(|| modified(&run_dir)).unwrap_or(activity)),
                    |r| r.start,
                );
                if self.runs.len() >= 8192 && known.is_none() {
                    self.runs.clear();
                }
                self.runs.insert(
                    id,
                    Run {
                        start,
                        last_activity,
                        label: label.clone(),
                    },
                );
                out.push(Event {
                    at,
                    kind: EventKind::ChildObserved(ChildObservation {
                        key: root.key,
                        session: session.clone(),
                        id: run.into(),
                        label,
                        start,
                        last_activity,
                        end: None,
                    }),
                });
            }
        }
        out
    }

    pub fn scan(&mut self, base: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Claude) {
            let Some(session) = root.session.as_ref().filter(|id| safe_id(id)) else {
                continue;
            };
            let Some(project) = project_dir(base, root, session) else {
                continue;
            };
            let transcript = project.join(format!("{session}.jsonl"));
            if self.changed(root.key, &transcript) {
                for value in lines(&transcript) {
                    if value["sessionId"].as_str() == Some(session)
                        && let Some(title) = value["aiTitle"].as_str()
                    {
                        let title: String = title.trim().chars().take(128).collect();
                        if !title.is_empty() {
                            if self.titles.len() >= 1024 {
                                self.titles.clear();
                            }
                            self.titles.insert(root.key, title);
                        }
                        continue;
                    }
                    if let Some(event) = usage(&value, root, "", at) {
                        out.push(event);
                    }
                }
            }
            let mut dirs = vec![(project.join(session).join("subagents"), 0)];
            let mut count = 0;
            while let Some((dir, depth)) = dirs.pop() {
                let Ok(entries) = std::fs::read_dir(dir) else {
                    continue;
                };
                for entry in entries.take(512).filter_map(Result::ok) {
                    let Ok(kind) = entry.file_type() else {
                        continue;
                    };
                    if kind.is_dir() && depth < 2 {
                        dirs.push((entry.path(), depth + 1));
                        continue;
                    }
                    let name = entry.file_name();
                    let Some(name) = name.to_str() else {
                        continue;
                    };
                    let Some(id) = name
                        .strip_prefix("agent-")
                        .and_then(|s| s.strip_suffix(".meta.json"))
                        .filter(|id| safe_id(id))
                    else {
                        continue;
                    };
                    if !kind.is_file() || count >= 128 {
                        continue;
                    }
                    count += 1;
                    let meta = entry.path();
                    let data = meta.with_file_name(format!("agent-{id}.jsonl"));
                    let changed_meta = self.changed(root.key, &meta);
                    let changed_data = self.changed(root.key, &data);
                    if !changed_meta && !changed_data {
                        continue;
                    }
                    let meta_bytes = std::fs::read(&meta).unwrap_or_default();
                    if meta_bytes.len() > 65536 {
                        continue;
                    }
                    let Ok(metadata) = serde_json::from_slice::<Value>(&meta_bytes) else {
                        continue;
                    };
                    let values = lines(&data);
                    let mut times = values.iter().filter_map(|v| epoch(&v["timestamp"]));
                    let Some(first) = times.next() else {
                        continue;
                    };
                    let (start, last_activity) =
                        times.fold((first, first), |(a, b), t| (a.min(t), b.max(t)));
                    let label = metadata["agentType"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(128)
                        .collect();
                    let end = values
                        .last()
                        .and_then(|v| v["message"]["stop_reason"].as_str())
                        .filter(|s| matches!(*s, "end_turn" | "stop_sequence"))
                        .map(|_| last_activity);
                    out.push(Event {
                        at,
                        kind: EventKind::ChildObserved(ChildObservation {
                            key: root.key,
                            session: session.clone(),
                            id: id.into(),
                            label,
                            start,
                            last_activity,
                            end,
                        }),
                    });
                    for value in &values {
                        if let Some(event) = usage(value, root, &format!("{id}:"), at) {
                            out.push(event);
                        }
                    }
                }
            }
        }
        out
    }
}

pub async fn run(
    mut views: watch::Receiver<Arc<LiveView>>,
    tx: mpsc::Sender<Event>,
    rescan: Arc<Notify>,
) {
    let base = std::env::var_os("SWITCHBOARD_CLAUDE_PROJECTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude/projects")
        });
    let sessions = std::env::var_os("SWITCHBOARD_CLAUDE_SESSIONS")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".claude/sessions")
        });
    let codex = std::env::var_os("SWITCHBOARD_CODEX_INDEX")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join(".codex/session_index.jsonl")
        });
    let mut scanner = Scanner::default();
    let mut full = true;
    let mut quiet_ticks = 0;
    loop {
        let roots = views.borrow_and_update().targets.clone();
        let path = base.clone();
        let sessions = sessions.clone();
        let codex = codex.clone();
        let result = tokio::task::spawn_blocking(move || {
            let at = chrono::Utc::now().timestamp_millis();
            let mut events = scanner.workflows(&path, &roots, at);
            if full {
                events.extend(scanner.scan(&path, &roots, at));
                events.extend(scanner.names(&sessions, &roots, at));
                events.extend(scanner.codex_names(&codex, &roots, at));
            }
            (scanner, events)
        })
        .await;
        let Ok((next, events)) = result else {
            return;
        };
        scanner = next;
        for event in events {
            if tx.send(event).await.is_err() {
                return;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(5)) => {
                quiet_ticks += 1;
                full = quiet_ticks >= 4;
            },
            _ = rescan.notified() => full = true,
            changed = views.changed() => {
                if changed.is_err() {
                    return;
                }
                full = true;
            },
        }
        if full {
            quiet_ticks = 0;
        }
    }
}
