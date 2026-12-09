use serde_json::json;
use switchboard::{
    model::bursts::{Entry, Mark},
    pi::marks,
};

const AT: &str = "2026-11-05T12:00:00.000Z";
const MS: i64 = 1_793_880_000_000;

fn only(value: serde_json::Value) -> Vec<Mark> {
    marks(&value).0.into_iter().map(|e| e.mark).collect()
}

#[test]
fn should_mark_inbound_when_a_user_message_carries_text() {
    let line = json!({"type":"message","timestamp":AT,"message":{"role":"user","content":[{"type":"text","text":"hi"}]}});
    assert_eq!(
        marks(&line).0,
        vec![Entry {
            at: MS,
            mark: Mark::Inbound
        }]
    );
    let plain = json!({"type":"message","timestamp":AT,"message":{"role":"user","content":"hi"}});
    assert_eq!(only(plain), vec![Mark::Inbound]);
}

#[test]
fn should_mark_activity_when_a_user_message_has_no_text() {
    let line = json!({"type":"message","timestamp":AT,"message":{"role":"user","content":[{"type":"image"}]}});
    assert_eq!(only(line), vec![Mark::Activity]);
}

#[test]
fn should_mark_a_bash_call_with_its_detail_when_the_assistant_runs_bash() {
    let line = json!({"type":"message","timestamp":AT,"message":{"role":"assistant","stopReason":"toolUse","content":[
        {"type":"text","text":"running"},
        {"type":"toolCall","id":"call_1","name":"bash","arguments":{"command":"API_TOKEN=abc cargo test","description":"run tests"}},
        {"type":"toolCall","id":"call_2","name":"read","arguments":{"path":"x"}}
    ]}});
    let (entries, details) = marks(&line);
    let found: Vec<Mark> = entries.into_iter().map(|e| e.mark).collect();
    assert_eq!(
        found,
        vec![
            Mark::ToolUse {
                id: "call_1".into(),
                bash: true,
                last: false
            },
            Mark::ToolUse {
                id: "call_2".into(),
                bash: false,
                last: false
            },
            Mark::Model,
        ]
    );
    assert_eq!(details.len(), 1);
    assert_eq!(details[0].0, "call_1");
    assert!(!details[0].1.command.contains("abc"));
    assert_eq!(details[0].1.description, "run tests");
}

#[test]
fn should_end_the_turn_when_the_assistant_stops_without_a_tool() {
    let line = json!({"type":"message","timestamp":AT,"message":{"role":"assistant","stopReason":"stop","content":[]}});
    assert_eq!(only(line), vec![Mark::TurnEnd]);
}

#[test]
fn should_mark_a_tool_result_without_a_background_task_when_pi_reports_one() {
    let line = json!({"type":"message","timestamp":AT,"toolUseResult":{"backgroundTaskId":"b1"},"message":{"role":"toolResult","toolCallId":"call_1","content":[{"type":"text","text":"Command running in background with ID: b2"}]}});
    assert_eq!(
        only(line),
        vec![Mark::ToolResult {
            id: "call_1".into(),
            background: None
        }]
    );
}

#[test]
fn should_ignore_claude_line_shapes_when_reading_a_pi_entry() {
    let handback = json!({"type":"assistant","timestamp":AT,"message":{"content":[{"type":"tool_use","id":"t1","name":"SubagentHandback","input":{}}],"stop_reason":"tool_use"}});
    assert!(marks(&handback).0.is_empty());
    let queued = json!({"type":"queue-operation","operation":"enqueue","timestamp":AT,"content":"<task-id>abc</task-id>"});
    assert!(marks(&queued).0.is_empty());
    let task = json!({"type":"message","timestamp":AT,"message":{"role":"user","content":"<task-id>abc</task-id>"}});
    assert_eq!(only(task), vec![Mark::Inbound]);
}

#[test]
fn should_skip_a_tool_call_when_its_id_is_unsafe() {
    let line = json!({"type":"message","timestamp":AT,"message":{"role":"assistant","stopReason":"toolUse","content":[
        {"type":"toolCall","id":"call|1","name":"bash","arguments":{"command":"ls"}}
    ]}});
    let (entries, details) = marks(&line);
    assert_eq!(
        entries.into_iter().map(|e| e.mark).collect::<Vec<_>>(),
        vec![Mark::Model]
    );
    assert!(details.is_empty());
}

#[test]
fn should_keep_no_entries_when_the_line_has_no_timestamp() {
    let line = json!({"type":"message","message":{"role":"user","content":"hi"}});
    assert!(marks(&line).0.is_empty());
}
