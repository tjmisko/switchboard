//! The pi harness: its transcript entries as Claude-shaped lines.

pub mod paths;
pub mod scan;

use crate::{
    backfill::BackfillRequest,
    model::{bursts::Segments, events::Event},
    process::ProcessKey,
    transcript::{Writer, call_details, call_events, entries, raw_lines, segment_events, slim},
};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

fn block(block: &Value) -> Option<Value> {
    match block["type"].as_str()? {
        "text" => Some(json!({"type": "text", "text": block["text"]})),
        "toolCall" if block["name"] == "bash" => Some(
            json!({"type": "tool_use", "id": block["id"], "name": "Bash", "input": block["arguments"]}),
        ),
        "toolCall" => Some(json!({"type": "tool_use", "id": block["id"], "input": {}})),
        _ => None,
    }
}

// A pi message entry as the Claude transcript line that `transcript` reads.
pub fn claude_line(value: &Value) -> Option<Value> {
    if value["type"] != "message" {
        return None;
    }
    let message = &value["message"];
    let line = |kind: &str, message: Value| {
        Some(json!({"type": kind, "timestamp": value["timestamp"], "message": message}))
    };
    match message["role"].as_str()? {
        "user" => line("user", json!({"content": message["content"]})),
        "toolResult" => line(
            "user",
            json!({"content": [{"type": "tool_result", "tool_use_id": message["toolCallId"]}]}),
        ),
        "assistant" => {
            let content: Vec<Value> = message["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(block)
                .collect();
            let stop = if message["stopReason"] == "toolUse" {
                "tool_use"
            } else {
                "end_turn"
            };
            line(
                "assistant",
                json!({"content": content, "stop_reason": stop}),
            )
        }
        _ => None,
    }
}

// The payload the extension sends on `message_end`, so a backfilled row and the live one share a key.
pub fn usage(value: &Value, key: ProcessKey, session: &str) -> Option<Event> {
    let message = &value["message"];
    if value["type"] != "message" || message["role"] != "assistant" {
        return None;
    }
    let at = message["timestamp"].as_i64()?;
    let id = match message["responseId"].as_str().filter(|id| !id.is_empty()) {
        Some(id) => id.to_owned(),
        None => format!("pi-{at}"),
    };
    let used = &message["usage"];
    let payload = json!({
        "session_id": session,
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
        if let Some(event) = usage(&value, request.key, &request.session) {
            send(event);
        }
        let Some(line) = claude_line(&value) else {
            return;
        };
        let line = slim(line);
        found.extend(entries(&line));
        details.extend(call_details(&line));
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
        .for_each(send);
}
