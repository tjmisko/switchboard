//! The pi harness: its transcript entries as activity marks.

pub mod paths;
#[cfg(feature = "history")]
pub mod rebuild;
pub mod scan;

use crate::{
    backfill::BackfillRequest,
    model::{
        bursts::{Entry, Mark, Segments},
        events::{ChildObservation, Event, EventKind},
    },
    process::ProcessKey,
    transcript::{
        CallDetail, Writer, bash_detail, call_events, epoch, raw_lines, safe_id, segment_events,
        tracked_command,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

// Names the extension sent before it used neutral ones.
pub const HOOK_ALIASES: [(&str, &str); 1] = [("PermissionResolved", "AttentionClear")];

fn tool_use(block: &Value) -> Option<(Mark, Option<(String, CallDetail)>)> {
    if block["type"] != "toolCall" {
        return None;
    }
    let id = block["id"].as_str().filter(|id| safe_id(id))?.to_owned();
    let command = block["arguments"]["command"].as_str().unwrap_or_default();
    let bash = block["name"] == "bash" && tracked_command(command);
    let detail = bash.then(|| {
        let description = block["arguments"]["description"]
            .as_str()
            .unwrap_or_default();
        (id.clone(), bash_detail(command, description))
    });
    let mark = Mark::ToolUse {
        id,
        bash,
        last: false,
    };
    Some((mark, detail))
}

// A pi message entry as the activity marks and bash call details the segmenter reads.
pub fn marks(value: &Value) -> (Vec<Entry>, Vec<(String, CallDetail)>) {
    let mut marks = Vec::new();
    let mut details = Vec::new();
    let message = &value["message"];
    if value["type"] != "message" {
        return (Vec::new(), details);
    }
    match message["role"].as_str() {
        Some("user") => {
            let content = &message["content"];
            let text = content.is_string()
                || content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|block| block["type"] == "text" && block["text"].is_string());
            if text {
                marks.push(Mark::Inbound);
            }
        }
        Some("toolResult") => {
            if let Some(id) = message["toolCallId"].as_str().filter(|id| safe_id(id)) {
                marks.push(Mark::ToolResult {
                    id: id.to_owned(),
                    background: None,
                });
            }
        }
        Some("assistant") => {
            for (mark, detail) in message["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(tool_use)
            {
                marks.push(mark);
                details.extend(detail);
            }
            marks.push(if message["stopReason"] == "toolUse" {
                Mark::Model
            } else {
                Mark::TurnEnd
            });
        }
        _ => return (Vec::new(), details),
    }
    let Some(at) = epoch(&value["timestamp"]) else {
        return (Vec::new(), details);
    };
    if marks.is_empty() {
        marks.push(Mark::Activity);
    }
    let entries = marks.into_iter().map(|mark| Entry { at, mark }).collect();
    (entries, details)
}

pub fn summary_turn(value: &Value) -> Option<(&'static str, String)> {
    if value["type"] != "message" {
        return None;
    }
    let message = &value["message"];
    let role = match message["role"].as_str()? {
        "user" => "User",
        "assistant" => "Assistant",
        _ => return None,
    };
    Some((
        role,
        crate::summary::text_parts(&message["content"], &["text"]),
    ))
}

// The payload the extension sends on `message_end`, so a backfilled row and the live one share a key.
pub fn usage(value: &Value, key: ProcessKey, session: &str, child: Option<&str>) -> Option<Event> {
    let message = &value["message"];
    if value["type"] != "message" || message["role"] != "assistant" {
        return None;
    }
    let at = message["timestamp"].as_i64()?;
    let id = match message["responseId"].as_str().filter(|id| !id.is_empty()) {
        Some(id) => id.to_owned(),
        None => format!("pi-{at}"),
    };
    let id = match child {
        Some(child) => format!("{child}:{id}"),
        None => id,
    };
    let used = &message["usage"];
    let payload = json!({
        "session_id": session,
        "agent_id": child,
        "message_id": id,
        "model": message["model"],
        "provider": message["provider"],
        "input_tokens": used["input"],
        "output_tokens": used["output"],
        "cache_read_tokens": used["cacheRead"],
        "cache_write_tokens": used["cacheWrite"],
        "cost_total": used["cost"]["total"],
    });
    crate::hook::parse(&payload, "Usage", Some(key), at)
}

pub fn backfill(request: &BackfillRequest, send: &mut impl FnMut(Event)) {
    let at = chrono::Utc::now().timestamp_millis();
    let mut found = Vec::new();
    let mut details = HashMap::new();
    raw_lines(&request.dir, 0, |value| {
        if let Some(event) = usage(&value, request.key, &request.session, None) {
            send(event);
        }
        let (fresh, fresh_details) = marks(&value);
        found.extend(fresh);
        details.extend(fresh_details);
    });
    let writer = Writer {
        key: request.key.into(),
        session: &request.session,
        id: "",
        label: None,
    };
    let (next, events) = segment_events(&found, &Segments::default(), &writer, at);
    events.into_iter().for_each(&mut *send);
    call_events(&next, &details, &HashSet::new(), &writer, at)
        .into_iter()
        .for_each(&mut *send);
    for (id, path) in paths::children(&request.dir) {
        child_backfill(request, &id, &path, send);
    }
}

// The name a session was given, kept as the latest `session_info` entry.
pub fn session_name(value: &Value) -> Option<String> {
    if value["type"] != "session_info" {
        return None;
    }
    let name: String = value["name"]
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect();
    (!name.is_empty()).then_some(name)
}

pub struct Child {
    pub label: String,
    pub entries: Vec<Entry>,
    pub details: HashMap<String, CallDetail>,
    pub usage: Vec<Event>,
    pub finished: bool,
}

const CHILD_STALE_MS: i64 = 30 * 60_000;

pub fn read_child(path: &Path, key: ProcessKey, session: &str, id: &str) -> Child {
    let mut child = Child {
        label: String::new(),
        entries: Vec::new(),
        details: HashMap::new(),
        usage: Vec::new(),
        finished: false,
    };
    raw_lines(path, 0, |value| {
        if let Some(name) = session_name(&value) {
            child.label = name;
            return;
        }
        if let Some(event) = usage(&value, key, session, Some(id)) {
            child.usage.push(event);
        }
        if value["type"] == "message" {
            let message = &value["message"];
            child.finished = message["role"] == "assistant" && message["stopReason"] != "toolUse";
        }
        let (entries, details) = marks(&value);
        child.entries.extend(entries);
        child.details.extend(details);
    });
    if child.label.is_empty() {
        child.label = "subagent".into();
    }
    child
}

fn child_backfill(request: &BackfillRequest, id: &str, path: &Path, send: &mut impl FnMut(Event)) {
    let at = chrono::Utc::now().timestamp_millis();
    let child = read_child(path, request.key, &request.session, id);
    child.usage.into_iter().for_each(&mut *send);
    let writer = Writer {
        key: request.key.into(),
        session: &request.session,
        id,
        label: Some(&child.label),
    };
    let (next, events) = segment_events(&child.entries, &Segments::default(), &writer, at);
    call_events(&next, &child.details, &HashSet::new(), &writer, at)
        .into_iter()
        .for_each(&mut *send);
    for event in events {
        let EventKind::ChildObserved(burst) = event.kind else {
            send(event);
            continue;
        };
        // A child still running is left open for the hook to close.
        let running = !child.finished && at - burst.last_activity <= CHILD_STALE_MS;
        let end = if running {
            burst.end
        } else {
            Some(burst.end.unwrap_or(burst.last_activity))
        };
        send(Event {
            at,
            kind: EventKind::ChildObserved(ChildObservation { end, ..burst }),
        });
    }
}
