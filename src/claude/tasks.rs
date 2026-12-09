//! Background tasks from Claude hook payloads.

use crate::{
    hook::parse,
    model::agents::AgentKey,
    model::events::{Action, Event, EventKind, TaskDeclared},
    model::tasks::{TaskId, TaskKind},
    process::ProcessKey,
    transcript::{safe_id, task_command},
    wire,
};
use serde_json::Value;

fn in_flight(task: &Value) -> bool {
    let Some(task) = task.as_object() else {
        return false;
    };
    match task.get("status") {
        None => true,
        Some(status) => matches!(status.as_str(), Some("running" | "pending")),
    }
}

pub fn parse_all(payload: &Value, event: &str, key: Option<ProcessKey>, at: i64) -> Vec<Event> {
    let mut events: Vec<Event> = parse(payload, event, key, at).into_iter().collect();
    if let Some(error) = payload.get("error").and_then(Value::as_str)
        && let Some(EventKind::Hook(hook)) = events.first_mut().map(|first| &mut first.kind)
        && matches!(hook.action, Action::RunFailed | Action::RunLimited)
    {
        let message = payload
            .get("last_assistant_message")
            .and_then(Value::as_str)
            .unwrap_or_default();
        hook.action = if crate::claude::limit(error, message) {
            Action::RunLimited
        } else {
            Action::RunFailed
        };
    }
    let interrupted = payload.get("is_interrupt").and_then(Value::as_bool) == Some(true);
    if event == "PostToolUseFailure"
        && interrupted
        && let Some(mut end) = parse(payload, "RunEnd", key, at)
    {
        if let EventKind::Hook(hook) = &mut end.kind {
            hook.correlation = None;
            hook.writer = String::new();
        }
        events.push(end);
    }
    let declared = events.first().and_then(|first| match &first.kind {
        EventKind::Hook(hook) => Some((
            hook.key,
            hook.session.clone(),
            hook.action == Action::RunEnd && hook.writer.is_empty(),
        )),
        _ => None,
    });
    let Some((key, session, run_end)) = declared else {
        return events;
    };
    if event == "PostToolUse"
        && let Some(task) = started(payload, key, &session, at)
    {
        events.push(Event {
            at,
            kind: EventKind::TaskStarted(task),
        });
    }
    let background = payload.get("background_tasks").and_then(Value::as_array);
    let crons = payload.get("session_crons").and_then(Value::as_array);
    if run_end && (background.is_some() || crons.is_some()) {
        let tasks = background
            .into_iter()
            .flatten()
            .filter(|task| in_flight(task))
            .filter_map(|task| listed(task, key, &session, at))
            .chain(
                crons
                    .into_iter()
                    .flatten()
                    .filter_map(|cron| scheduled(cron, key, &session, at)),
            )
            .take(wire::SNAPSHOT_CAP)
            .collect();
        events.push(Event {
            at,
            kind: EventKind::TaskSnapshot {
                key,
                session,
                tasks,
            },
        });
    }
    events
}

fn started(payload: &Value, key: Option<AgentKey>, session: &str, at: i64) -> Option<TaskDeclared> {
    let response = payload.get("tool_response")?;
    let text = |name: &str| response.get(name).and_then(Value::as_str);
    let launched = text("status") == Some("async_launched");
    let (id, kind, command, role) = if let Some(id) = text("backgroundTaskId") {
        let command = payload["tool_input"]["command"].as_str().map(task_command);
        (id, TaskKind::Process, command, None)
    } else {
        let workflow = text("taskType") == Some("local_workflow");
        let id = text("agentId")
            .filter(|_| launched)
            .or_else(|| text("taskId").filter(|_| launched || workflow))?;
        (id, TaskKind::Agent, None, None)
    };
    if !safe_id(id) {
        return None;
    }
    Some(TaskDeclared {
        key,
        session: session.to_owned(),
        id: TaskId::Harness(id.to_owned()),
        kind,
        command,
        role,
        start: at,
    })
}

fn listed(task: &Value, key: Option<AgentKey>, session: &str, at: i64) -> Option<TaskDeclared> {
    let id = task
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| safe_id(id))?;
    let (kind, role) = match task.get("type").and_then(Value::as_str)? {
        "shell" => (TaskKind::Process, None),
        "subagent" | "workflow" | "teammate" | "cloud session" => (TaskKind::Agent, None),
        // A monitor with no command, server or tool is a websocket watch that only waits for the user.
        "monitor"
            if ["command", "server", "tool"]
                .iter()
                .all(|name| task.get(name).is_none()) =>
        {
            return None;
        }
        "monitor" => (TaskKind::Process, None),
        "MCP task" => (TaskKind::External, None),
        _ => return None,
    };
    let command = match kind {
        TaskKind::Process => task
            .get("command")
            .and_then(Value::as_str)
            .map(task_command),
        _ => None,
    };
    Some(TaskDeclared {
        key,
        session: session.to_owned(),
        id: TaskId::Harness(id.to_owned()),
        kind,
        command,
        role,
        start: at,
    })
}

fn scheduled(cron: &Value, key: Option<AgentKey>, session: &str, at: i64) -> Option<TaskDeclared> {
    let id = cron
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| safe_id(id))?;
    let text = |name: &str| {
        cron.get(name)
            .and_then(Value::as_str)
            .map(task_command)
            .filter(|text| !text.is_empty())
    };
    Some(TaskDeclared {
        key,
        session: session.to_owned(),
        id: TaskId::Harness(format!("cron_{id}")),
        kind: TaskKind::Timer,
        command: text("prompt").or_else(|| text("schedule")),
        role: None,
        start: at,
    })
}
