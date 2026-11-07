use crate::{
    events::{Action, Event, EventKind, Provided},
    harness::Source,
};
use serde_json::Value;

pub const PROVIDER_MAX: usize = 2048;
pub const PROVIDER_SKEW_MS: i64 = 60_000;

const CWD_MAX: usize = 1024;
const LABEL_MAX: usize = 128;
const SESSION_MAX: usize = 200;
const PREFIXED_MAX: usize = 256;

pub fn parse(bytes: &[u8], now: i64) -> Result<Event, &'static str> {
    if bytes.len() > PROVIDER_MAX {
        return Err("datagram too large");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "not utf-8")?;
    let value: Value = serde_json::from_str(text).map_err(|_| "not json")?;
    let Some(object) = value.as_object() else {
        return Err("not an object");
    };
    if object.get("v").and_then(Value::as_u64) != Some(1) {
        return Err("unsupported version");
    }
    let source = object
        .get("source")
        .and_then(Value::as_str)
        .and_then(Source::parse)
        .ok_or("bad source")?;
    let id = object
        .get("session_id")
        .and_then(Value::as_str)
        .filter(|id| (1..=SESSION_MAX).contains(&id.len()))
        .filter(|id| !id.chars().any(char::is_control))
        .ok_or("bad session_id")?;
    let session = format!("{}:{id}", source.as_str());
    if session.len() > PREFIXED_MAX {
        return Err("bad session_id");
    }
    let action = match object.get("event").and_then(Value::as_str).ok_or("bad event")? {
        "SessionStart" => Some(Action::SessionStart),
        "RunStart" => Some(Action::RunStart),
        "RunEnd" => Some(Action::RunEnd),
        "RunFailed" => Some(Action::RunFailed),
        "AttentionRaise" => Some(Action::AttentionRaise),
        "AttentionClear" => Some(Action::AttentionClear),
        "SessionEnd" => Some(Action::SessionEnd),
        "Heartbeat" => None,
        _ => return Err("bad event"),
    };
    let cwd = match object.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(path)) => Some(path)
            .filter(|path| path.starts_with('/') && path.len() <= CWD_MAX && !path.contains('\0'))
            .map(std::path::PathBuf::from),
        Some(_) => return Err("bad cwd"),
    };
    let label = match object.get("label") {
        None | Some(Value::Null) => None,
        Some(Value::String(label)) => Some(
            label
                .chars()
                .filter(|c| !c.is_control())
                .take(LABEL_MAX)
                .collect::<String>(),
        )
        .filter(|label| !label.is_empty()),
        Some(_) => return Err("bad label"),
    };
    let claim = match (object.get("pid"), object.get("starttime")) {
        (None, None) => None,
        (Some(pid), Some(starttime)) => Some((
            pid.as_i64()
                .and_then(|pid| i32::try_from(pid).ok())
                .ok_or("bad pid")?,
            starttime.as_u64().ok_or("bad starttime")?,
        )),
        _ => return Err("pid and starttime come together"),
    };
    let at = object
        .get("at")
        .and_then(Value::as_i64)
        .filter(|at| at.abs_diff(now) <= PROVIDER_SKEW_MS as u64)
        .unwrap_or(now);
    Ok(Event {
        at,
        kind: EventKind::Provided(Provided {
            source,
            session,
            action,
            label,
            cwd,
            claim,
            process: None,
        }),
    })
}
