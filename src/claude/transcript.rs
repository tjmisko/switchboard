use crate::{
    model::events::{Action, Event, EventKind, Hook, Usage},
    transcript::{
        CallDetail, bash_detail, epoch, raw_lines, safe_id, task_command, tracked_command,
    },
};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub fn lines(path: &Path, from: u64, mut each: impl FnMut(Value)) -> u64 {
    raw_lines(path, from, |value| each(slim(value)))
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
                    Some("Bash") if tracked_command(typed) => "bash",
                    Some("SubagentHandback") => "last",
                    _ => "",
                };
                if kind != "bash" {
                    out.push(json!(["use", id, kind]));
                    continue;
                }
                let description = block["input"]["description"].as_str().unwrap_or_default();
                let detail = bash_detail(typed, description);
                out.push(json!([
                    "use",
                    id,
                    kind,
                    detail.command,
                    detail.description,
                    detail.category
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

pub fn usage(
    value: &Value,
    key: impl Into<crate::model::agents::AgentKey>,
    session: &str,
    child: Option<&str>,
    at: i64,
) -> Option<Event> {
    let message = value.get("message")?;
    let id = message.get("id")?.as_str()?;
    let model = message
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let usage = message.get("usage")?;
    let prefix = child.map_or(0, |child| child.len() + 1);
    if id.is_empty() || id.len() + prefix > 255 || model.len() > 256 {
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
            message: match child {
                Some(child) => format!("{child}:{id}"),
                None => id.to_owned(),
            },
            child: child.map(str::to_owned),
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
