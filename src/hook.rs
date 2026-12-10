//! Parses hook payloads into events.

pub mod emit;

use crate::{
    model::agents::AgentKey,
    model::events::{Action, ChildKind, ChildObservation, Event, EventKind, Hook, Usage},
    process::ProcessKey,
};
use serde_json::Value;

pub fn parse(payload: &Value, event: &str, key: Option<ProcessKey>, at: i64) -> Option<Event> {
    let session = payload.get("session_id")?.as_str()?.to_owned();
    if session.len() > 256 || session.is_empty() {
        return None;
    }
    let writer = payload
        .get("agent_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let tool = payload
        .get("tool_name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let user_input = payload.get("user_input").and_then(Value::as_bool) == Some(true);
    if event == "Usage" {
        return usage(payload, key, session, at);
    }
    if event == "ChildObserved" {
        return child(payload, key, session, at);
    }
    let action = match event {
        "SessionStart" => Action::SessionStart,
        "SessionEnd" => Action::SessionEnd,
        "UserPromptSubmit" | "RunStart" => Action::RunStart,
        "Stop" | "RunEnd" => Action::RunEnd,
        "Interrupt" => Action::RunEnd,
        "StopFailure" | "RunFailed" if crate::limit::payload(payload) => Action::RunLimited,
        "StopFailure" | "RunFailed" => Action::RunFailed,
        "PermissionRequest" | "AttentionRaise" => Action::AttentionRaise,
        "PreToolUse" if user_input => Action::AttentionRaise,
        "PreToolUse" | "ToolStart" => Action::ToolStart,
        "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" | "AttentionClear"
        | "PermissionResolved" => Action::AttentionClear,
        "ChildActivity" => Action::RunStart,
        "ChildSpawn" | "ChildStop" | "SubagentStart" | "SubagentStop" => Action::Rescan,
        _ => return None,
    };
    let correlation = payload
        .get("tool_use_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let label = payload
        .get("session_name")
        .and_then(Value::as_str)
        .map(|s| s.chars().take(128).collect::<String>())
        .filter(|s| !s.is_empty());
    if action == Action::ToolStart && correlation.is_none() {
        return None;
    }
    let tool = (!tool.is_empty()).then(|| tool.chars().take(64).collect());
    Some(Event {
        at,
        kind: EventKind::Hook(Hook {
            key: key.map(AgentKey::Process),
            session,
            writer,
            correlation,
            action,
            user_input,
            label,
            tool,
            hint: false,
            model: identity(payload, "model"),
            provider: identity(payload, "provider"),
            agent_type: identity(payload, "agent_type"),
        }),
    })
}

fn identity(payload: &Value, name: &str) -> Option<String> {
    let text = payload.get(name)?.as_str()?;
    let text: String = text.chars().filter(|c| !c.is_control()).take(128).collect();
    (!text.is_empty()).then_some(text)
}

fn child(payload: &Value, key: Option<ProcessKey>, session: String, at: i64) -> Option<Event> {
    let id = payload.get("agent_id")?.as_str()?;
    if id.is_empty() || id.len() > 256 {
        return None;
    }
    let label: String = payload
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(128)
        .collect();
    let start = payload.get("start")?.as_i64()?;
    let last_activity = payload
        .get("last_activity")
        .and_then(Value::as_i64)
        .unwrap_or(at)
        .max(start);
    let end = payload
        .get("end")
        .and_then(Value::as_i64)
        .map(|end| end.max(start));
    Some(Event {
        at,
        kind: EventKind::ChildObserved(ChildObservation {
            key: AgentKey::Process(key?),
            session,
            id: id.to_owned(),
            label,
            start,
            last_activity,
            end,
            blocking: payload.get("blocking").and_then(Value::as_bool) == Some(true),
            in_flight: false,
            kind: ChildKind::Plain,
        }),
    })
}

fn usage(payload: &Value, key: Option<ProcessKey>, session: String, at: i64) -> Option<Event> {
    let message = payload.get("message_id")?.as_str()?;
    if message.is_empty() || message.len() > 256 {
        return None;
    }
    let provider = identity(payload, "provider");
    let child = payload
        .get("agent_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty() && id.len() <= 256)
        .map(str::to_owned);
    let model: String = payload
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .chars()
        .take(128)
        .collect();
    let count = |name: &str| payload.get(name).and_then(Value::as_u64).unwrap_or(0);
    let cost_micros = payload
        .get("cost_total")
        .and_then(Value::as_f64)
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
        .map(|cost| (cost * 1_000_000.0).round() as u64);
    Some(Event {
        at,
        kind: EventKind::Usage(Usage {
            at,
            key: AgentKey::Process(key?),
            session,
            message: message.to_owned(),
            child,
            model,
            provider,
            tokens: [
                count("input_tokens"),
                count("output_tokens"),
                count("cache_read_tokens"),
                count("cache_write_tokens"),
            ],
            cost_micros,
        }),
    })
}
