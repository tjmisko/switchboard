//! Shared transcript line reader.

use crate::model::events::{Action, Event, EventKind, Hook, Usage};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::OnceLock,
};

const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const LINE_LIMIT: usize = 1024 * 1024;

pub fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub fn epoch(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        chrono::DateTime::parse_from_rfc3339(value.as_str()?)
            .ok()
            .map(|t| t.timestamp_millis())
    })
}

pub(crate) fn slim(value: Value) -> Value {
    if value["type"] == "ai-title" {
        return serde_json::json!({"aiTitle": value["aiTitle"], "sessionId": value["sessionId"]});
    }
    let results: Vec<_> = value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| value["type"] == "user" && block["type"] == "tool_result")
        .filter_map(|block| block["tool_use_id"].as_str().filter(|id| safe_id(id)))
        .collect();
    serde_json::json!({"timestamp": value["timestamp"], "tool_results": results, "marks": marks(&value), "task_marks": task_marks(&value), "message": {
        "id": value["message"]["id"], "model": value["message"]["model"],
        "usage": value["message"]["usage"], "stop_reason": value["message"]["stop_reason"]
    }})
}

fn marks(value: &Value) -> Vec<Value> {
    use serde_json::json;
    let content = &value["message"]["content"];
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut out = Vec::new();
    match value["type"].as_str() {
        Some("assistant") => {
            for block in blocks.iter().filter(|block| block["type"] == "tool_use") {
                let Some(id) = block["id"].as_str().filter(|id| safe_id(id)) else {
                    continue;
                };
                let typed = block["input"]["command"].as_str().unwrap_or_default();
                let kind = match block["name"].as_str() {
                    Some("Bash") if !timer(typed) && !server(typed) => "bash",
                    Some("SubagentHandback") => "last",
                    _ => "",
                };
                if kind != "bash" {
                    out.push(json!(["use", id, kind]));
                    continue;
                }
                let command = block["input"]["command"].as_str().unwrap_or_default();
                let description = block["input"]["description"].as_str().unwrap_or_default();
                out.push(json!([
                    "use",
                    id,
                    kind,
                    clip(&redact(command), COMMAND_CHARS),
                    clip(description, DESCRIPTION_CHARS),
                    crate::model::commands::category(command, &patterns().wrapper)
                ]));
            }
            let stop = value["message"]["stop_reason"].as_str();
            let ended = matches!(stop, Some("end_turn" | "stop_sequence"));
            out.push(json!([if ended { "end" } else { "model" }]));
        }
        Some("api-request") => out.push(json!(["model"])),
        Some("user") => {
            let mut inbound = content.as_str().map(|text| vec![text]).unwrap_or_default();
            for block in blocks {
                if block["type"] == "text" {
                    inbound.extend(block["text"].as_str());
                    continue;
                }
                if block["type"] != "tool_result" {
                    continue;
                }
                let Some(id) = block["tool_use_id"].as_str().filter(|id| safe_id(id)) else {
                    continue;
                };
                out.push(json!(["result", id, background_task(value, block)]));
            }
            if !inbound.is_empty() {
                out.push(json!(["in"]));
            }
            out.extend(
                inbound
                    .into_iter()
                    .filter_map(task_done)
                    .map(|task| json!(["done", task])),
            );
        }
        Some("attachment") if value["attachment"]["type"] == "queued_command" => {
            out.extend(
                value["attachment"]["prompt"]
                    .as_str()
                    .and_then(task_done)
                    .map(|task| json!(["done", task])),
            );
        }
        Some("queue-operation") if value["operation"] == "enqueue" => {
            out.extend(
                value["content"]
                    .as_str()
                    .and_then(task_done)
                    .map(|task| json!(["done", task])),
            );
        }
        _ => {}
    }
    if out.is_empty() && epoch(&value["timestamp"]).is_some() {
        out.push(json!(["seen"]));
    }
    out
}

const COMMAND_CHARS: usize = 300;
const DESCRIPTION_CHARS: usize = 200;

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn redact(command: &str) -> String {
    redact_url_credentials(&redact_headers(&redact_secret_flags(&redact_assignments(
        command,
    ))))
}

const SECRET_WORDS: [&str; 8] = [
    "token",
    "secret",
    "pass",
    "key",
    "authorization",
    "credential",
    "bearer",
    "cookie",
];

fn secret_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    SECRET_WORDS.iter().any(|word| lower.contains(word))
}

fn opens_word(chars: &[char], at: usize) -> bool {
    at == 0
        || chars[at - 1].is_whitespace()
        || matches!(
            chars[at - 1],
            '\'' | '"' | '(' | ';' | '&' | '|' | '`' | '{'
        )
}

fn value_end(chars: &[char], from: usize) -> usize {
    let Some(&first) = chars.get(from) else {
        return from;
    };
    if first == '\'' || first == '"' {
        return chars[from + 1..]
            .iter()
            .position(|c| *c == first)
            .map_or(chars.len(), |n| from + n + 2);
    }
    chars[from..]
        .iter()
        .position(|c| c.is_whitespace() || matches!(c, '\'' | '"' | ';' | '&' | '|' | ')'))
        .map_or(chars.len(), |n| from + n)
}

fn redact_secret_flags(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        let flag = chars[at] == '-' && chars.get(at + 1) == Some(&'-') && opens_word(&chars, at);
        if !flag {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let name_end = chars[at + 2..]
            .iter()
            .position(|c| !(c.is_ascii_alphanumeric() || *c == '_' || *c == '-'))
            .map_or(chars.len(), |n| at + 2 + n);
        let name: String = chars[at + 2..name_end].iter().collect();
        if chars.get(name_end) != Some(&'=') || !secret_name(&name) {
            out.extend(&chars[at..name_end]);
            at = name_end;
            continue;
        }
        out.extend(&chars[at..=name_end]);
        out.push('…');
        at = value_end(&chars, name_end + 1);
    }
    out
}

fn redact_headers(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let lower: Vec<char> = command.to_lowercase().chars().collect();
    if lower.len() != chars.len() {
        return command.to_owned();
    }
    let starts = |at: usize, needle: &str| {
        lower[at..]
            .iter()
            .take(needle.chars().count())
            .copied()
            .eq(needle.chars())
    };
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        let header = starts(at, "authorization:");
        let bearer = starts(at, "bearer ");
        if !header && !bearer {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let label_len = if header { 14 } else { 7 };
        out.extend(&chars[at..at + label_len]);
        out.push('…');
        let rest = at + label_len;
        at = if header {
            chars[rest..]
                .iter()
                .position(|c| matches!(c, '\'' | '"' | '\n'))
                .map_or(chars.len(), |n| rest + n)
        } else {
            value_end(&chars, rest)
        };
    }
    out
}

fn redact_url_credentials(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        out.push(chars[at]);
        at += 1;
        let scheme_end = at >= 3 && chars[at - 3..at] == [':', '/', '/'];
        if !scheme_end {
            continue;
        }
        let authority_end = chars[at..]
            .iter()
            .position(|c| c.is_whitespace() || matches!(c, '/' | '\'' | '"'))
            .map_or(chars.len(), |n| at + n);
        let Some(at_sign) = chars[at..authority_end].iter().rposition(|c| *c == '@') else {
            continue;
        };
        out.push('…');
        at += at_sign;
    }
    out
}

fn redact_assignments(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        let word_start = opens_word(&chars, at);
        let name_start = at;
        let name_end = chars[at..]
            .iter()
            .position(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
            .map_or(chars.len(), |n| at + n);
        let named =
            name_end > at && !chars[at].is_ascii_digit() && chars.get(name_end) == Some(&'=');
        let quoted_start = at > 0 && matches!(chars[at - 1], '\'' | '"');
        let secret_in_quotes =
            !quoted_start || secret_name(&chars[at..name_end].iter().collect::<String>());
        if !(word_start && named && secret_in_quotes) {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        out.extend(&chars[at..=name_end]);
        out.push('…');
        at = name_end + 1;
        let enclosing = name_start
            .checked_sub(1)
            .and_then(|before| chars.get(before))
            .copied()
            .filter(|c| matches!(c, '\'' | '"'));
        let mut quote = None;
        let mut depth = 0usize;
        while let Some(&c) = chars.get(at) {
            if quote.is_none() && depth == 0 && (Some(c) == enclosing || matches!(c, ';' | ')')) {
                break;
            }
            match quote {
                Some(open) => {
                    if c == open {
                        quote = None;
                    }
                }
                None if c == '\'' || c == '"' => quote = Some(c),
                None if c == '(' => depth += 1,
                None if c == ')' => depth = depth.saturating_sub(1),
                None if c.is_whitespace() && depth == 0 => break,
                None => {}
            }
            at += 1;
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CallDetail {
    pub command: String,
    pub description: String,
    pub category: String,
}

pub fn call_details(value: &Value) -> Vec<(String, CallDetail)> {
    let text = |mark: &Value, i: usize| mark[i].as_str().unwrap_or_default().to_owned();
    value["marks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|mark| mark[0] == "use" && mark[2] == "bash")
        .filter_map(|mark| {
            let id = mark[1].as_str().filter(|id| safe_id(id))?.to_owned();
            let detail = CallDetail {
                command: text(mark, 3),
                description: text(mark, 4),
                category: text(mark, 5),
            };
            Some((id, detail))
        })
        .collect()
}

fn patterns() -> &'static crate::config::ServerPatterns {
    static PATTERNS: OnceLock<crate::config::ServerPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        crate::config::server_patterns().unwrap_or_else(|error| {
            eprintln!("switchboard: server commands use defaults, config unreadable: {error}");
            Default::default()
        })
    })
}

pub(crate) fn server(command: &str) -> bool {
    let patterns = patterns();
    crate::model::commands::server(command, &patterns.server, &patterns.work)
}

pub(crate) fn timer(command: &str) -> bool {
    crate::model::commands::timer(command)
}

pub fn task_command(raw: &str) -> String {
    clip(&redact(raw.trim()), COMMAND_CHARS)
}

fn background_task<'a>(value: &'a Value, block: &'a Value) -> Option<&'a str> {
    if let Some(id) = value["toolUseResult"]["backgroundTaskId"].as_str() {
        return Some(id).filter(|id| safe_id(id));
    }
    let text = block["content"]
        .as_str()
        .or_else(|| block["content"][0]["text"].as_str())?;
    let rest = text
        .strip_prefix("Command running in background with ID: ")
        .or_else(|| {
            let (head, tail) = text.split_once("moved to the background (ID: ")?;
            head.starts_with("Command did not complete").then_some(tail)
        })?;
    let end = rest
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(rest.len());
    Some(&rest[..end]).filter(|id| safe_id(id))
}

fn task_marks(value: &Value) -> Vec<Value> {
    use serde_json::json;
    let mut out: Vec<Value> = Vec::new();
    let mut start = |id: &str, kind: &str, command: Option<String>, call: Option<&str>| {
        if out.iter().any(|mark| mark[0] == "start" && mark[1] == id) {
            return;
        }
        out.push(json!(["start", id, kind, command, call]));
    };
    let content = &value["message"]["content"];
    let blocks = content.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut inbound: Vec<&str> = Vec::new();
    match value["type"].as_str() {
        Some("user") => {
            let result = &value["toolUseResult"];
            let launched = result["status"] == "async_launched";
            if let Some(id) = result["agentId"].as_str().filter(|id| safe_id(id))
                && (result["isAsync"] == true || launched)
            {
                start(id, "agent", None, None);
            } else if let Some(id) = result["taskId"].as_str().filter(|id| safe_id(id))
                && (launched || result["taskType"] == "local_workflow")
            {
                start(id, "agent", None, None);
            }
            inbound.extend(content.as_str());
            for block in blocks {
                if block["type"] == "text" {
                    inbound.extend(block["text"].as_str());
                    continue;
                }
                if block["type"] != "tool_result" {
                    continue;
                }
                let Some(id) = background_task(value, block) else {
                    continue;
                };
                let call = block["tool_use_id"].as_str().filter(|call| safe_id(call));
                let command = call.and_then(|call| {
                    blocks
                        .iter()
                        .find(|used| used["type"] == "tool_use" && used["id"] == call)
                        .and_then(|used| used["input"]["command"].as_str())
                        .map(task_command)
                });
                start(id, "process", command, call);
            }
        }
        Some("assistant") => {
            for block in blocks.iter().filter(|block| block["type"] == "tool_use") {
                let Some(call) = block["id"].as_str().filter(|call| safe_id(call)) else {
                    continue;
                };
                let Some(command) = block["input"]["command"].as_str() else {
                    continue;
                };
                out.push(json!(["call", call, task_command(command)]));
            }
        }
        Some("attachment") if value["attachment"]["type"] == "queued_command" => {
            inbound.extend(value["attachment"]["prompt"].as_str());
        }
        Some("queue-operation") if value["operation"] == "enqueue" => {
            inbound.extend(value["content"].as_str());
        }
        _ => {}
    }
    for id in inbound.into_iter().filter_map(task_done) {
        if out.iter().any(|mark| mark[0] == "end" && mark[1] == id) {
            continue;
        }
        out.push(json!(["end", id]));
    }
    out
}

const TASK_CALLS_KEPT: usize = 256;

pub fn task_events(
    value: &Value,
    key: impl Into<crate::model::agents::AgentKey>,
    session: &str,
    at: i64,
    calls: &mut std::collections::HashMap<String, String>,
) -> Vec<Event> {
    use crate::model::events::TaskDeclared;
    use crate::model::tasks::{EndReason, TaskId, TaskKind};
    let Some(at) = epoch(&value["timestamp"]).filter(|time| *time >= 0 && *time <= at) else {
        return Vec::new();
    };
    let key = Some(key.into());
    let marks = match value.get("task_marks").and_then(Value::as_array) {
        Some(marks) => marks.clone(),
        None => task_marks(value),
    };
    marks
        .iter()
        .filter_map(|mark| {
            if mark[0] == "call" {
                let call = mark[1].as_str().filter(|call| safe_id(call))?;
                if calls.len() >= TASK_CALLS_KEPT {
                    calls.clear();
                }
                calls.insert(call.to_owned(), mark[2].as_str()?.to_owned());
                return None;
            }
            let id = TaskId::Harness(mark[1].as_str().filter(|id| safe_id(id))?.to_owned());
            let kind = match mark[0].as_str()? {
                "end" => {
                    return Some(EventKind::TaskEnded {
                        key,
                        session: session.into(),
                        id,
                        reason: EndReason::Exited,
                    });
                }
                "start" if mark[2] == "agent" => TaskKind::Agent,
                "start" if mark[2] == "process" => TaskKind::Process,
                _ => return None,
            };
            Some(EventKind::TaskStarted(TaskDeclared {
                key,
                session: session.into(),
                id,
                kind,
                command: mark[3]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| calls.remove(mark[4].as_str()?)),
                role: None,
                start: at,
            }))
        })
        .map(|kind| Event { at, kind })
        .collect()
}

fn task_done(text: &str) -> Option<&str> {
    let (_, rest) = text.split_once("<task-id>")?;
    let (id, _) = rest.split_once("</task-id>")?;
    Some(id).filter(|id| safe_id(id))
}

pub fn entries(value: &Value) -> Vec<crate::model::bursts::Entry> {
    use crate::model::bursts::{Entry, Mark};
    let Some(at) = epoch(&value["timestamp"]) else {
        return Vec::new();
    };
    let text = |mark: &Value, i: usize| mark[i].as_str().map(str::to_owned);
    value["marks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|mark| {
            let mark = match mark[0].as_str()? {
                "in" => Mark::Inbound,
                "model" => Mark::Model,
                "end" => Mark::TurnEnd,
                "use" => Mark::ToolUse {
                    id: text(mark, 1)?,
                    bash: mark[2] == "bash",
                    last: mark[2] == "last",
                },
                "result" => Mark::ToolResult {
                    id: text(mark, 1)?,
                    background: text(mark, 2),
                },
                "done" => Mark::TaskDone {
                    task: text(mark, 1)?,
                },
                "seen" => Mark::Activity,
                _ => return None,
            };
            Some(Entry { at, mark })
        })
        .collect()
}

pub fn tool_results(
    value: &Value,
    key: impl Into<crate::model::agents::AgentKey>,
    session: &str,
    writer: &str,
    at: i64,
) -> Vec<Event> {
    let Some(at) = epoch(&value["timestamp"]).filter(|time| *time >= 0 && *time <= at) else {
        return Vec::new();
    };
    let key = key.into();
    value["tool_results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().filter(|id| safe_id(id)))
        .map(|id| Event {
            at,
            kind: EventKind::Hook(Hook {
                key: Some(key),
                session: session.into(),
                writer: writer.into(),
                correlation: Some(id.into()),
                action: Action::AttentionClear,
                user_input: false,
                label: None,
                tool: None,
                hint: false,
                model: None,
                provider: None,
                agent_type: None,
            }),
        })
        .collect()
}

pub fn lines(path: &Path, from: u64, each: impl FnMut(Value)) -> u64 {
    read_lines(path, from, true, each)
}

pub fn raw_lines(path: &Path, from: u64, each: impl FnMut(Value)) -> u64 {
    read_lines(path, from, false, each)
}

fn read_lines(path: &Path, from: u64, slimmed: bool, mut each: impl FnMut(Value)) -> u64 {
    let Ok(file) = File::open(path) else {
        return from;
    };
    let Ok(meta) = file.metadata() else {
        return from;
    };
    if !meta.is_file() {
        return from;
    }
    let len = meta.len();
    let from = if len < from { 0 } else { from };
    if len - from > FILE_LIMIT {
        return len;
    }
    let mut reader = BufReader::new(file);
    if reader.seek(SeekFrom::Start(from)).is_err() {
        return from;
    }
    let mut consumed = 0;
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let Ok(n) = reader.read_until(b'\n', &mut bytes) else {
            break;
        };
        if n == 0 || bytes.last() != Some(&b'\n') {
            break;
        }
        consumed += n as u64;
        if bytes.len() > LINE_LIMIT {
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            each(if slimmed { slim(value) } else { value });
        }
    }
    from + consumed
}

pub fn usage(
    value: &Value,
    key: impl Into<crate::model::agents::AgentKey>,
    session: &str,
    prefix: &str,
    at: i64,
) -> Option<Event> {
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
            key: key.into(),
            session: session.into(),
            at: epoch(&value["timestamp"])?,
            message: format!("{prefix}{id}"),
            model: model.into(),
            provider: None,
            tokens,
            cost_micros: None,
        }),
    })
}

pub fn agent_transcripts(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .take(4096)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name();
            let id = name
                .to_str()?
                .strip_prefix("agent-")?
                .strip_suffix(".jsonl")?;
            safe_id(id).then(|| (id.to_owned(), e.path()))
        })
        .collect()
}

pub fn agent_label(dir: &Path, id: &str) -> String {
    let Ok(bytes) = std::fs::read(dir.join(format!("agent-{id}.meta.json"))) else {
        return String::new();
    };
    if bytes.len() > 65536 {
        return String::new();
    }
    let Ok(meta) = serde_json::from_slice::<Value>(&bytes) else {
        return String::new();
    };
    meta["agentType"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(128)
        .collect()
}

pub fn tool_calls(
    segments: &crate::model::bursts::Segments,
    details: &std::collections::HashMap<String, CallDetail>,
    skip: &std::collections::HashSet<String>,
    session: &str,
    writer: &str,
) -> Vec<crate::model::events::ToolCall> {
    segments
        .calls
        .iter()
        .filter(|call| !skip.contains(&call.id))
        .filter_map(|call| {
            let end = call.end?;
            let detail = details.get(&call.id).cloned().unwrap_or_default();
            Some(crate::model::events::ToolCall {
                session: session.into(),
                writer: writer.into(),
                id: call.id.clone(),
                start: call.start,
                end,
                command: detail.command,
                description: detail.description,
                category: if detail.category.is_empty() {
                    "?".into()
                } else {
                    detail.category
                },
            })
        })
        .collect()
}

pub fn call_events(
    segments: &crate::model::bursts::Segments,
    details: &std::collections::HashMap<String, CallDetail>,
    skip: &std::collections::HashSet<String>,
    writer: &Writer,
    now: i64,
) -> Vec<Event> {
    tool_calls(segments, details, skip, writer.session, writer.id)
        .into_iter()
        .map(|call| Event {
            at: now,
            kind: EventKind::ToolCallObserved(call),
        })
        .collect()
}

pub struct Writer<'a> {
    pub key: crate::model::agents::AgentKey,
    pub session: &'a str,
    pub id: &'a str,
    pub label: Option<&'a str>,
}

pub fn segment_events(
    entries: &[crate::model::bursts::Entry],
    previous: &crate::model::bursts::Segments,
    writer: &Writer,
    now: i64,
) -> (crate::model::bursts::Segments, Vec<Event>) {
    use crate::model::events::{ChildObservation, ToolWait};
    let next = crate::model::bursts::segment(entries, now);
    let last = next.last.unwrap_or_default();
    let mut out = Vec::new();
    if let Some(label) = writer.label {
        for burst in &next.bursts {
            let open = burst.end.is_none();
            let in_flight = open && next.in_flight;
            let seen = previous.bursts.contains(burst);
            if seen
                && !(open && (next.last != previous.last || next.in_flight != previous.in_flight))
            {
                continue;
            }
            out.push(Event {
                at: now,
                kind: EventKind::ChildObserved(ChildObservation {
                    key: writer.key,
                    session: writer.session.into(),
                    id: writer.id.into(),
                    label: label.into(),
                    start: burst.start,
                    last_activity: burst.end.unwrap_or(last.max(burst.start)),
                    end: burst.end,
                    blocking: false,
                    in_flight,
                }),
            });
        }
    }
    for wait in next
        .waits
        .iter()
        .filter(|wait| !previous.waits.contains(wait))
    {
        out.push(Event {
            at: now,
            kind: EventKind::ToolWaitObserved(ToolWait {
                key: writer.key,
                session: writer.session.into(),
                writer: writer.id.into(),
                start: wait.start,
                end: wait.end,
            }),
        });
    }
    (next, out)
}

#[derive(Default)]
pub(crate) struct Segmented {
    entries: Vec<crate::model::bursts::Entry>,
    emitted: crate::model::bursts::Segments,
    details: HashMap<String, crate::transcript::CallDetail>,
    sent: HashSet<String>,
}

const SEGMENT_ENTRY_LIMIT: usize = 500_000;

impl Segmented {
    pub(crate) fn resegment(
        &mut self,
        fresh: Vec<crate::model::bursts::Entry>,
        fresh_details: Vec<(String, crate::transcript::CallDetail)>,
        writer: &Writer,
        at: i64,
    ) -> Vec<Event> {
        let open = self
            .emitted
            .bursts
            .last()
            .is_some_and(|burst| burst.end.is_none())
            || self.emitted.waits.iter().any(|wait| wait.end.is_none())
            || self.emitted.calls.iter().any(|call| call.end.is_none());
        if fresh.is_empty() && !open {
            return Vec::new();
        }
        self.entries.extend(fresh);
        self.details.extend(fresh_details);
        if self.entries.len() > SEGMENT_ENTRY_LIMIT {
            let excess = self.entries.len() - SEGMENT_ENTRY_LIMIT;
            self.entries.drain(..excess);
        }
        let (next, mut events) = segment_events(&self.entries, &self.emitted, writer, at);
        let calls = call_events(&next, &self.details, &self.sent, writer, at);
        self.sent.extend(
            next.calls
                .iter()
                .filter(|call| call.end.is_some())
                .map(|call| call.id.clone()),
        );
        events.extend(calls);
        self.emitted = next;
        if let Some(watermark) = crate::model::bursts::keep_from(&self.entries, at) {
            self.entries.retain(|entry| entry.at >= watermark);
        }
        let listed: HashSet<&str> = self
            .entries
            .iter()
            .filter_map(|entry| match &entry.mark {
                crate::model::bursts::Mark::ToolUse { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        self.details.retain(|id, _| listed.contains(id.as_str()));
        self.sent.retain(|id| listed.contains(id.as_str()));
        events
    }
}
