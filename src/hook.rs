//! Parses hook payloads into events.

use crate::{
    harness::{Custom, Harness},
    model::agents::AgentKey,
    model::events::{Action, ChildObservation, Event, EventKind, Hook, TaskDeclared, Usage},
    model::tasks::{TaskId, TaskKind},
    process::{self, ProcessKey},
    transcript::{safe_id, task_command},
    wire,
};
use serde_json::Value;
use std::io::{self, Read};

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
    let user_input =
        tool == "AskUserQuestion" || tool == "request_user_input" || tool == "ExitPlanMode";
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

pub fn claude_provider(var: impl Fn(&str) -> Option<String>) -> &'static str {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty() && v != "0");
    if set("CLAUDE_CODE_USE_BEDROCK") {
        return "bedrock";
    }
    if set("CLAUDE_CODE_USE_VERTEX") {
        return "vertex";
    }
    if set("CLAUDE_CODE_USE_FOUNDRY") {
        return "foundry";
    }
    "anthropic"
}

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
        "monitor" if ["command", "server", "tool"].iter().all(|name| task.get(name).is_none()) => return None,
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
        }),
    })
}

fn usage(payload: &Value, key: Option<ProcessKey>, session: String, at: i64) -> Option<Event> {
    let message = payload.get("message_id")?.as_str()?;
    if message.is_empty() || message.len() > 256 {
        return None;
    }
    let provider = identity(payload, "provider");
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

pub struct Ancestor {
    pub key: ProcessKey,
    pub comm: String,
    pub args: Vec<String>,
    pub tty_nr: i32,
    pub app_server: bool,
}

pub fn pick_root(
    ancestors: impl Iterator<Item = Ancestor>,
    harness: Harness,
    customs: &[Custom],
) -> Option<ProcessKey> {
    for ancestor in ancestors {
        if ancestor.app_server {
            return None;
        }
        let Some((found, _)) = Harness::from_comm(&ancestor.comm, customs)
            .or_else(|| Some((Harness::from_argv0(&ancestor.args)?, None)))
        else {
            continue;
        };
        return (found == harness).then_some(ancestor.key);
    }
    None
}

fn ancestors() -> impl Iterator<Item = Ancestor> {
    let mut pid = std::process::id() as i32;
    let mut steps = 0;
    std::iter::from_fn(move || {
        if steps >= 32 || pid <= 1 {
            return None;
        }
        steps += 1;
        let stat = crate::sys::stat(pid).ok()??;
        let args = crate::sys::cmdline(pid).unwrap_or_default();
        let built_in =
            Harness::from_comm(&stat.comm, &[]).is_some() || Harness::from_argv0(&args).is_some();
        let app_server = built_in && args.iter().any(|arg| arg == "app-server");
        let ancestor = Ancestor {
            key: ProcessKey {
                pid,
                starttime: stat.starttime,
                boot: process::boot_id(),
            },
            comm: stat.comm,
            args,
            tty_nr: stat.tty,
            app_server,
        };
        pid = if stat.ppid == pid { 0 } else { stat.ppid };
        Some(ancestor)
    })
}

fn root(harness: Harness, customs: &[Custom]) -> Option<ProcessKey> {
    pick_root(ancestors(), harness, customs)
}

fn root_by_cwd(harness: Harness, cwd: &std::path::Path, customs: &[Custom]) -> Option<ProcessKey> {
    let mut matches = process::scan_harnesses(customs)?
        .into_iter()
        .filter(|p| p.harness == harness && p.cwd.as_deref() == Some(cwd));
    let only = matches.next()?;
    matches.next().is_none().then(|| only.process_key())
}

pub fn main() {
    let mut stdin = io::stdin().lock();
    let mut bytes = Vec::new();
    let _ = stdin.by_ref().take(65537).read_to_end(&mut bytes);
    let _ = io::copy(&mut stdin, &mut io::sink());
    // An agent started by the summarize command is not a session to track.
    if std::env::var_os(crate::summary::GUARD).is_some() {
        return;
    }
    if bytes.len() > 65536 {
        return;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return;
    }
    let customs = crate::harness::load_customs()
        .map(|(customs, _)| customs)
        .unwrap_or_default();
    let Some(harness) = Harness::configured(&args[0], &customs) else {
        return;
    };
    let Ok(mut payload) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    if let Harness::External(source) = harness
        && let Some(id) = payload.get("session_id").and_then(Value::as_str)
        && !id.is_empty()
    {
        payload["session_id"] = format!("{}:{id}", source.as_str()).into();
    }
    if harness == Harness::Claude && payload.get("provider").is_none() {
        payload["provider"] = claude_provider(|name| std::env::var(name).ok()).into();
    }
    let key = root(harness, &customs).or_else(|| {
        if harness == Harness::Codex {
            return None;
        }
        let cwd = payload.get("cwd")?.as_str()?;
        root_by_cwd(harness, std::path::Path::new(cwd), &customs)
    });
    let Ok(socket) = crate::wire::record_sender() else {
        return;
    };
    let _ = socket.set_nonblocking(true);
    let events = parse_all(
        &payload,
        &args[1],
        key,
        chrono::Utc::now().timestamp_millis(),
    );
    for record in events {
        let Ok(bytes) = wire::encode(&record) else {
            continue;
        };
        let _ = crate::wire::send_record(
            &socket,
            &bytes,
            &crate::config::hooks_socket(),
            std::time::Duration::from_millis(50),
        );
    }
}
