use crate::{
    events::{Action, Event, EventKind, Hook},
    harness::Harness,
    process::{self, ProcessKey},
    wire,
};
use serde_json::Value;
use std::{
    io::{self, Read},
    os::unix::net::UnixDatagram,
    str::FromStr,
};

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
    let action = match event {
        "SessionStart" => Action::SessionStart,
        "SessionEnd" => Action::SessionEnd,
        "UserPromptSubmit" | "RunStart" => Action::RunStart,
        "Stop" | "RunEnd" => Action::RunEnd,
        "StopFailure" | "RunFailed" => Action::RunFailed,
        "PermissionRequest" | "AttentionRaise" => Action::AttentionRaise,
        "PreToolUse" if user_input => Action::AttentionRaise,
        "PostToolUse" | "AttentionClear" => Action::AttentionClear,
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
        .map(|s| s.chars().take(128).collect());
    Some(Event {
        at,
        kind: EventKind::Hook(Hook {
            key,
            session,
            writer,
            correlation,
            action,
            user_input,
            label,
        }),
    })
}

fn root(harness: Harness) -> Option<ProcessKey> {
    let mut pid = std::process::id() as i32;
    let mut found = None;
    for _ in 0..32 {
        let Ok(stat) = procfs::process::Process::new(pid).and_then(|p| p.stat()) else {
            break;
        };
        if stat.tty_nr != 0 && Harness::from_str(&stat.comm).ok() == Some(harness) {
            found = Some(ProcessKey {
                pid,
                starttime: stat.starttime,
                boot: process::boot_id(),
            });
        }
        if stat.ppid <= 1 || stat.ppid == pid {
            break;
        }
        pid = stat.ppid;
    }
    found
}

pub fn main() {
    let mut stdin = io::stdin().lock();
    let mut bytes = Vec::new();
    let _ = stdin.by_ref().take(65537).read_to_end(&mut bytes);
    let _ = io::copy(&mut stdin, &mut io::sink());
    if bytes.len() > 65536 {
        return;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return;
    }
    let Ok(harness) = Harness::from_str(&args[0]) else {
        return;
    };
    let Ok(payload) = serde_json::from_slice(&bytes) else {
        return;
    };
    let Some(record) = parse(
        &payload,
        &args[1],
        root(harness),
        chrono::Utc::now().timestamp_millis(),
    ) else {
        return;
    };
    let Ok(bytes) = wire::encode(&record) else {
        return;
    };
    let Ok(socket) = UnixDatagram::unbound() else {
        return;
    };
    let _ = socket.set_nonblocking(true);
    let _ = socket.send_to(&bytes, crate::config::runtime_dir().join("hooks.sock"));
}
