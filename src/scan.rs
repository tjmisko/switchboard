//! Scans Claude artifacts and Codex rollouts for children, workflows, usage and limits.

use crate::{
    backfill::{self, BackfillRequest},
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
    harness::Harness,
    model::live::{LiveView, Target},
    model::agents::AgentKey,
    model::status::Status,
    transcript::{Writer, agent_label, agent_transcripts, call_details, call_events, entries, epoch, lines, raw_lines, safe_id, segment_events, task_events, tool_results, usage},
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::sync::{Notify, mpsc, watch};

#[derive(Default)]
pub struct Scanner {
    cursors: HashMap<(AgentKey, PathBuf), u64>,
    sessions: HashMap<AgentKey, String>,
    markers: Option<PathBuf>,
    backfills: Vec<BackfillRequest>,
    titles: HashMap<AgentKey, String>,
    runs: HashMap<(AgentKey, String), Run>,
    workers: HashMap<(AgentKey, String, String), (i64, i64, bool)>,
    dead: HashMap<(AgentKey, String), (Option<SystemTime>, Option<SystemTime>)>,
    links: HashMap<AgentKey, (String, i64)>,
    codex_cursors: HashMap<PathBuf, u64>,
    codex_sessions: HashMap<AgentKey, String>,
    codex_paths: HashMap<String, PathBuf>,
    segmented: HashMap<(AgentKey, PathBuf), Segmented>,
    task_calls: HashMap<AgentKey, HashMap<String, String>>,
}

#[derive(Default)]
struct Segmented {
    entries: Vec<crate::model::bursts::Entry>,
    emitted: crate::model::bursts::Segments,
    details: HashMap<String, crate::transcript::CallDetail>,
    sent: HashSet<String>,
}

const SEGMENT_ENTRY_LIMIT: usize = 500_000;

const RUN_STALL_MS: i64 = 30 * 60_000;
const RUN_HEARTBEAT_MS: i64 = 60_000;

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

pub fn run_activity(real: i64, reported: Option<i64>, at: i64) -> i64 {
    let reported = reported.unwrap_or(real).max(real);
    let quiet = at - real;
    if quiet <= RUN_HEARTBEAT_MS || quiet > RUN_STALL_MS || at - reported < RUN_HEARTBEAT_MS {
        return reported;
    }
    at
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

fn ai_title(value: &Value, session: &str) -> Option<String> {
    if value["sessionId"].as_str() != Some(session) {
        return None;
    }
    let title: String = value["aiTitle"]
        .as_str()?
        .trim()
        .chars()
        .take(128)
        .collect();
    (!title.is_empty()).then_some(title)
}

fn session_record(path: &Path) -> Option<Value> {
    let bytes = std::fs::read(path).ok().filter(|b| b.len() <= 65536)?;
    serde_json::from_slice(&bytes).ok()
}

fn session_record_own(dir: &Path, root: &Target) -> Option<Value> {
    let key = root.key.process()?;
    let record = session_record(&dir.join(format!("{}.json", key.pid)))?;
    if record["pid"].as_i64() != Some(key.pid as i64)
        || record["procStart"].as_str() != Some(&key.starttime.to_string())
    {
        return None;
    }
    Some(record)
}

// A parked session runs in a background job; the terminal process only views it.
fn session_record_job(dir: &Path, own: &Value) -> Option<Value> {
    let job = own["parkedJobId"].as_str().filter(|id| !id.is_empty())?;
    std::fs::read_dir(dir)
        .ok()?
        .take(1024)
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .filter_map(|path| session_record(&path))
        .find(|record| record["jobId"].as_str() == Some(job))
}

fn session_name(dir: &Path, root: &Target) -> Option<String> {
    let own = session_record_own(dir, root)?;
    let record = session_record_job(dir, &own).unwrap_or(own);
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

fn session_link(dir: &Path, root: &Target) -> Option<(String, Option<i64>)> {
    let own = session_record_own(dir, root)?;
    let updated = own["updatedAt"].as_i64();
    let record = session_record_job(dir, &own).unwrap_or(own);
    let session = record["sessionId"]
        .as_str()
        .filter(|id| safe_id(id))?
        .to_owned();
    Some((session, updated))
}

impl Scanner {
    pub fn with_markers(mut self, dir: PathBuf) -> Self {
        self.markers = Some(dir);
        self
    }

    pub fn take_backfills(&mut self) -> Vec<BackfillRequest> {
        std::mem::take(&mut self.backfills)
    }

    fn remember_title(&mut self, key: AgentKey, title: String) {
        if self.titles.len() >= 1024 {
            self.titles.clear();
        }
        self.titles.insert(key, title);
    }

    fn read_new(
        &mut self,
        key: AgentKey,
        path: &Path,
        first: bool,
        tracked: &mut HashSet<(AgentKey, PathBuf)>,
    ) -> Vec<Value> {
        let id = (key, path.to_path_buf());
        tracked.insert(id.clone());
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Vec::new();
        };
        if !meta.is_file() {
            return Vec::new();
        }
        let from = match self.cursors.get(&id) {
            Some(cursor) => *cursor,
            None if first => meta.len(),
            None => 0,
        };
        let mut values = Vec::new();
        let end = lines(path, from, |value| values.push(value));
        self.cursors.insert(id, end);
        values
    }

    fn resegment(
        &mut self,
        path: &Path,
        fresh: Vec<crate::model::bursts::Entry>,
        fresh_details: Vec<(String, crate::transcript::CallDetail)>,
        writer: &Writer,
        at: i64,
    ) -> Vec<Event> {
        let id = (writer.key, path.to_path_buf());
        let state = self.segmented.entry(id).or_default();
        let open = state.emitted.bursts.last().is_some_and(|burst| burst.end.is_none())
            || state.emitted.waits.iter().any(|wait| wait.end.is_none())
            || state.emitted.calls.iter().any(|call| call.end.is_none());
        if fresh.is_empty() && !open {
            return Vec::new();
        }
        state.entries.extend(fresh);
        state.details.extend(fresh_details);
        if state.entries.len() > SEGMENT_ENTRY_LIMIT {
            let excess = state.entries.len() - SEGMENT_ENTRY_LIMIT;
            state.entries.drain(..excess);
        }
        let (next, mut events) = segment_events(&state.entries, &state.emitted, writer, at);
        let calls = call_events(&next, &state.details, &state.sent, writer, at);
        state.sent.extend(next.calls.iter().filter(|call| call.end.is_some()).map(|call| call.id.clone()));
        events.extend(calls);
        state.emitted = next;
        if let Some(watermark) = crate::model::bursts::keep_from(&state.entries, at) {
            state.entries.retain(|entry| entry.at >= watermark);
        }
        let listed: HashSet<&str> = state
            .entries
            .iter()
            .filter_map(|entry| match &entry.mark {
                crate::model::bursts::Mark::ToolUse { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        state.details.retain(|id, _| listed.contains(id.as_str()));
        state.sent.retain(|id| listed.contains(id.as_str()));
        events
    }

    fn wants_full_backfill(&self, session: &str, transcript: &Path, session_dir: &Path) -> bool {
        let Some(markers) = &self.markers else {
            return true;
        };
        backfill::full_needed(
            backfill::read_marker(markers, session),
            modified(transcript).map(millis),
            modified(session_dir).map(millis),
        )
    }

    pub fn names(&self, dir: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Claude) {
            let Some(name) =
                session_name(dir, root).or_else(|| self.titles.get(&root.key).cloned())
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

    pub fn links(&mut self, dir: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        self.links
            .retain(|key, _| roots.iter().any(|r| r.key == *key));
        let mut out = Vec::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Claude) {
            let Some((session, updated)) = session_link(dir, root) else {
                continue;
            };
            if root.session.as_ref() == Some(&session) {
                continue;
            }
            // The file's own write time, so a stale file loses to a newer hook binding.
            let at = updated.map_or(at, |u| u.min(at));
            if self.links.get(&root.key) == Some(&(session.clone(), at)) {
                continue;
            }
            self.links.insert(root.key, (session.clone(), at));
            out.push(Event {
                at,
                kind: EventKind::SessionStart {
                    key: root.key,
                    session,
                },
            });
        }
        out
    }

    pub fn codex_limits(&mut self, base: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Codex) {
            let Some(session) = root.session.as_ref().filter(|id| safe_id(id)) else {
                continue;
            };
            let path = match self.codex_paths.get(session) {
                Some(path) if path.exists() => path.clone(),
                _ => {
                    let Some(path) = codex_rollout(base, session) else {
                        continue;
                    };
                    self.codex_paths.insert(session.clone(), path.clone());
                    path
                }
            };
            let first = self.codex_sessions.get(&root.key) != Some(session);
            if first {
                self.codex_sessions.insert(root.key, session.clone());
            }
            let from = if first {
                0
            } else {
                *self.codex_cursors.get(&path).unwrap_or(&0)
            };
            let mut latest = None;
            let end = raw_lines(&path, from, |value| {
                if let Some(event) = codex_event(&value, root.key, session, at) {
                    latest = Some(event);
                }
            });
            self.codex_cursors.insert(path, end);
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
                    if let Some(key) = root.key.process() {
                        self.backfills.push(BackfillRequest {
                            key,
                            session: session.clone(),
                            dir: session_dir.clone(),
                            run: Some(run_dir.clone()),
                        });
                    }
                    out.push(Event {
                        at,
                        kind: EventKind::WorkflowObserved {
                            key: root.key,
                            run: crate::model::workflows::Run {
                                updated_at: at,
                                session: session.clone(),
                                id: run.into(),
                                label: open.label,
                                start: open.start,
                                last_activity: millis(snapshot),
                                end: Some(millis(snapshot)),
                                status: crate::claude::workflows::snapshot(&session_dir, run)
                                    .and_then(|v| v["status"].as_str().map(str::to_owned))
                                    .unwrap_or_else(|| "unknown".into()),
                            },
                        },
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
                let real = millis(activity);
                let known = self.runs.get(&id);
                let last_activity = run_activity(real, known.map(|r| r.last_activity), at);
                if known.is_some_and(|r| r.last_activity == last_activity) {
                    continue;
                }
                if known.is_none() && at - real > RUN_STALL_MS {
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
                    kind: EventKind::WorkflowObserved {
                        key: root.key,
                        run: crate::model::workflows::Run {
                            updated_at: at,
                            session: session.clone(),
                            id: run.into(),
                            label,
                            start,
                            last_activity,
                            end: None,
                            status: "running".into(),
                        },
                    },
                });
            }
        }
        out
    }

    pub fn scan(&mut self, base: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        let mut tracked = HashSet::new();
        let mut seen = HashSet::new();
        let mut resolved = HashSet::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Claude) {
            let Some(session) = root.session.as_ref().filter(|id| safe_id(id)) else {
                continue;
            };
            seen.insert(root.key);
            let Some(project) = project_dir(base, root, session) else {
                continue;
            };
            resolved.insert(root.key);
            let first = self.sessions.get(&root.key) != Some(session);
            if first {
                self.sessions.insert(root.key, session.clone());
            }
            let session_dir = project.join(session);
            let transcript = project.join(format!("{session}.jsonl"));
            if first {
                let mut latest = None;
                let end = lines(&transcript, 0, |value| {
                    if let Some(title) = ai_title(&value, session) {
                        latest = Some(title);
                    }
                });
                self.cursors.insert((root.key, transcript.clone()), end);
                if let Some(title) = latest {
                    self.remember_title(root.key, title);
                }
            }
            let mut fresh = Vec::new();
            let mut fresh_details = Vec::new();
            for value in self.read_new(root.key, &transcript, first, &mut tracked) {
                if let Some(title) = ai_title(&value, session) {
                    self.remember_title(root.key, title);
                    continue;
                }
                if let Some(event) = usage(&value, root.key, session, "", at) {
                    out.push(event);
                }
                out.extend(tool_results(&value, root.key, session, "", at));
                out.extend(task_events(&value, root.key, session, at, self.task_calls.entry(root.key).or_default()));
                fresh.extend(entries(&value));
                fresh_details.extend(call_details(&value));
            }
            let writer = Writer { key: root.key, session, id: "", label: None };
            out.extend(self.resegment(&transcript, fresh, fresh_details, &writer, at));
            let subagents = session_dir.join("subagents");
            for (id, data) in agent_transcripts(&subagents) {
                let values = self.read_new(root.key, &data, first, &mut tracked);
                let fresh: Vec<_> = values.iter().flat_map(entries).collect();
                let fresh_details: Vec<_> = values.iter().flat_map(call_details).collect();
                let label = agent_label(&subagents, &id);
                let writer = Writer { key: root.key, session, id: &id, label: Some(&label) };
                out.extend(self.resegment(&data, fresh, fresh_details, &writer, at));
                for value in &values {
                    out.extend(tool_results(value, root.key, session, &id, at));
                    if let Some(event) = usage(value, root.key, session, &format!("{id}:"), at) {
                        out.push(event);
                    }
                }
            }
            let live_runs: Vec<String> = self
                .runs
                .keys()
                .filter(|(key, _)| *key == root.key)
                .map(|(_, run)| run.clone())
                .collect();
            for run in live_runs {
                let dir = subagents.join("workflows").join(&run);
                let journal = crate::claude::workflows::journal(&dir);
                for (id, data) in agent_transcripts(&dir) {
                    let values = self.read_new(root.key, &data, first, &mut tracked);
                    let times: Vec<_> = values
                        .iter()
                        .filter_map(|v| epoch(&v["timestamp"]))
                        .collect();
                    let worker_key = (root.key, run.clone(), id.clone());
                    let previous = self.workers.get(&worker_key).copied();
                    let span = match (times.iter().min(), times.iter().max(), previous) {
                        (Some(start), Some(last), old) => Some((
                            old.map_or(*start, |s| s.0.min(*start)),
                            old.map_or(*last, |s| s.1.max(*last)),
                        )),
                        (_, _, Some((start, last, _))) => Some((start, last)),
                        _ => None,
                    };
                    if let Some((start, last)) = span {
                        let ended = journal.get(&id).is_some_and(|entry| entry.ended);
                        let current = (start, last, ended);
                        if previous != Some(current) {
                            self.workers.insert(worker_key, current);
                            let mut worker = crate::claude::workflows::metadata(&dir, session, &run, &id);
                            if let Some(entry) = journal.get(&id) {
                                if worker.description.is_empty() {
                                    worker.description = entry.label.clone();
                                }
                                if worker.phase.is_empty() {
                                    worker.phase = entry.phase.clone();
                                }
                            }
                            out.push(Event {
                                at,
                                kind: EventKind::WorkerObserved {
                                    child: ChildObservation {
                                        key: root.key,
                                        session: session.clone(),
                                        id: id.clone(),
                                        label: agent_label(&dir, &id),
                                        start,
                                        last_activity: last,
                                        end: ended.then_some(last),
                                        blocking: false, in_flight: false,
                                    },
                                    worker,
                                },
                            });
                        }
                    }
                    for value in values {
                        out.extend(tool_results(&value, root.key, session, &id, at));
                        if let Some(event) = usage(&value, root.key, session, &format!("{id}:"), at)
                        {
                            out.push(event);
                        }
                    }
                }
            }
            if first
                && let Some(key) = root.key.process()
                && self.wants_full_backfill(session, &transcript, &session_dir)
            {
                self.backfills.push(BackfillRequest {
                    key,
                    session: session.clone(),
                    dir: session_dir,
                    run: None,
                });
            }
        }
        self.cursors.retain(|id, _| {
            tracked.contains(id) || (seen.contains(&id.0) && !resolved.contains(&id.0))
        });
        self.segmented.retain(|id, _| self.cursors.contains_key(id));
        self.sessions.retain(|key, _| seen.contains(key));
        self.task_calls.retain(|key, _| seen.contains(key));
        self.workers.retain(|(key, run, _), _| {
            seen.contains(key) && self.runs.contains_key(&(*key, run.clone()))
        });
        out
    }
}

pub async fn run(
    mut views: watch::Receiver<Arc<LiveView>>,
    tx: mpsc::Sender<Event>,
    rescan: Arc<Notify>,
    backfills: mpsc::UnboundedSender<BackfillRequest>,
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
    let codex_sessions = codex
        .parent()
        .map(|parent| parent.join("sessions"))
        .unwrap_or_default();
    let mut scanner = Scanner::default().with_markers(backfill::marker_dir());
    let mut full = true;
    let mut quiet_ticks = 0;
    loop {
        let roots = views.borrow_and_update().targets.clone();
        let scan_transcripts = full
            || roots
                .iter()
                .any(|r| r.harness == Harness::Claude && r.status == Status::Permission);
        crate::counters::add(&crate::counters::SCAN_LOOPS, 1);
        if scan_transcripts {
            crate::counters::add(&crate::counters::SCAN_FULL, 1);
        }
        let scan_start = std::time::Instant::now();
        let path = base.clone();
        let sessions = sessions.clone();
        let codex = codex.clone();
        let codex_sessions = codex_sessions.clone();
        let result = tokio::task::spawn_blocking(move || {
            let at = chrono::Utc::now().timestamp_millis();
            let mut events = scanner.workflows(&path, &roots, at);
            if scan_transcripts {
                events.extend(scanner.links(&sessions, &roots, at));
                events.extend(scanner.scan(&path, &roots, at));
                events.extend(scanner.names(&sessions, &roots, at));
                events.extend(scanner.codex_names(&codex, &roots, at));
                events.extend(scanner.codex_limits(&codex_sessions, &roots, at));
            }
            (scanner, events)
        })
        .await;
        let Ok((next, events)) = result else {
            return;
        };
        scanner = next;
        crate::counters::since(&crate::counters::SCAN_US, scan_start);
        for request in scanner.take_backfills() {
            let _ = backfills.send(request);
        }
        for event in events {
            if tx.send(event).await.is_err() {
                return;
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(5)) => {
                crate::counters::add(&crate::counters::SCAN_WAKE_TIMER, 1);
                quiet_ticks += 1;
                full = quiet_ticks >= 4;
            },
            _ = rescan.notified() => {
                crate::counters::add(&crate::counters::SCAN_WAKE_RESCAN, 1);
                full = true;
            }
            changed = views.changed() => {
                if changed.is_err() {
                    return;
                }
                crate::counters::add(&crate::counters::SCAN_WAKE_VIEW, 1);
                full = true;
            },
        }
        if full {
            quiet_ticks = 0;
        }
    }
}
