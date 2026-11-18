mod common;

use serde_json::json;
use switchboard::{
    model::bursts::{Entry, Mark},
    transcript::{entries, lines},
};

fn read(name: &str, rows: &[serde_json::Value]) -> Vec<Entry> {
    let path = common::scratch(format!("switchboard-marks-{name}-{}.jsonl", std::process::id()));
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(&path, text).unwrap();
    let mut out = Vec::new();
    lines(&path, 0, |value| out.extend(entries(&value)));
    out
}

fn marks(entries: &[Entry]) -> Vec<Mark> {
    entries.iter().map(|entry| entry.mark.clone()).collect()
}

const T: &str = "2026-11-17T10:00:00.000Z";

#[test]
fn should_mark_bash_and_handback_tool_uses_when_an_assistant_calls_tools() {
    let got = read("uses", &[json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": "toolu_a", "name": "Bash", "input": {}},
        {"type": "tool_use", "id": "toolu_b", "name": "Read", "input": {}},
        {"type": "tool_use", "id": "toolu_c", "name": "SubagentHandback", "input": {}},
    ]}})]);
    assert_eq!(marks(&got), vec![
        Mark::ToolUse { id: "toolu_a".into(), bash: true, last: false },
        Mark::ToolUse { id: "toolu_b".into(), bash: false, last: false },
        Mark::ToolUse { id: "toolu_c".into(), bash: false, last: true },
        Mark::Model,
    ]);
    assert_eq!(got[0].at, 1_794_909_600_000);
}

#[test]
fn should_mark_a_turn_end_when_the_assistant_stops_with_end_turn() {
    let got = read("end", &[json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": "done"}]}})]);
    assert_eq!(marks(&got), vec![Mark::TurnEnd]);
}

#[test]
fn should_read_the_background_task_id_when_the_result_carries_one() {
    let got = read("bg", &[json!({"type": "user", "timestamp": T,
        "toolUseResult": {"backgroundTaskId": "b34lyf0m4"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "Command running in background with ID: b34lyf0m4. Output is being written to: /x"}]}})]);
    assert_eq!(marks(&got), vec![Mark::ToolResult { id: "toolu_a".into(), background: Some("b34lyf0m4".into()) }]);
}

#[test]
fn should_read_the_background_task_id_from_text_when_a_call_times_out_into_the_background() {
    let got = read("timeout", &[json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "Command did not complete within its 600s timeout and was moved to the background (ID: ba1z6fbb5). Output is being written to: /x"}]}})]);
    assert_eq!(marks(&got), vec![Mark::ToolResult { id: "toolu_a".into(), background: Some("ba1z6fbb5".into()) }]);
}

#[test]
fn should_not_read_a_background_id_when_command_output_merely_mentions_one() {
    let got = read("echo", &[json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "log: Command running in background with ID: zzz"}]}})]);
    assert_eq!(marks(&got), vec![Mark::ToolResult { id: "toolu_a".into(), background: None }]);
}

#[test]
fn should_mark_inbound_and_task_done_when_a_notification_arrives_as_a_user_message() {
    let got = read("notify", &[json!({"type": "user", "timestamp": T,
        "message": {"content": "<task-notification>\n<task-id>bcywmi9qd</task-id>\n<status>completed</status>"}})]);
    assert_eq!(marks(&got), vec![Mark::Inbound, Mark::TaskDone { task: "bcywmi9qd".into() }]);
}

#[test]
fn should_mark_task_done_when_a_queued_command_attachment_carries_a_notification() {
    let got = read("queued", &[json!({"type": "attachment", "timestamp": T,
        "attachment": {"type": "queued_command", "prompt": "<task-notification>\n<task-id>bcywmi9qd</task-id>"}})]);
    assert_eq!(marks(&got), vec![Mark::TaskDone { task: "bcywmi9qd".into() }]);
}

#[test]
fn should_mark_task_done_when_a_queue_operation_enqueues_a_notification() {
    let got = read("enqueue", &[json!({"type": "queue-operation", "operation": "enqueue", "timestamp": T,
        "content": "<task-notification>\n<task-id>bcywmi9qd</task-id>"})]);
    assert_eq!(marks(&got), vec![Mark::TaskDone { task: "bcywmi9qd".into() }]);
}

#[test]
fn should_not_mark_task_done_when_a_tool_result_mentions_a_task_id() {
    let got = read("result-task", &[json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "<task-id>abc</task-id>"}]}})]);
    assert_eq!(marks(&got), vec![Mark::ToolResult { id: "toolu_a".into(), background: None }]);
}

#[test]
fn should_mark_nothing_when_a_line_has_no_timestamp() {
    let got = read("untimed", &[
        json!({"type": "ai-title", "aiTitle": "x", "sessionId": "s"}),
        json!({"type": "assistant", "message": {"stop_reason": "end_turn"}}),
    ]);
    assert!(got.is_empty());
}

#[test]
fn should_mark_only_activity_when_a_timestamped_line_is_unrelated_or_has_a_bad_tool_id() {
    let got = read("noise", &[
        json!({"type": "attachment", "timestamp": T, "attachment": {"type": "prompt_snapshot"}}),
        json!({"type": "user", "timestamp": T, "message": {"content": [{"type": "tool_result", "tool_use_id": "bad id!", "content": ""}]}}),
    ]);
    assert_eq!(marks(&got), vec![Mark::Activity, Mark::Activity]);
}

#[test]
fn should_mark_plain_activity_when_a_timestamped_line_carries_no_other_mark() {
    let got = read("seen", &[json!({"type": "system", "timestamp": T, "subtype": "turn_duration"})]);
    assert_eq!(marks(&got), vec![Mark::Activity]);
}

fn bash_use(command: &str) -> Vec<Mark> {
    marks(&read(&format!("sleep-{}", command.len()), &[json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": "toolu_a", "name": "Bash", "input": {"command": command}}]}})]))
}

#[test]
fn should_not_mark_a_bash_wait_when_the_command_is_only_a_sleep() {
    for command in ["sleep 1500", "  sleep 30s ", "sleep 2m", "sleep 0.5"] {
        assert_eq!(bash_use(command)[0], Mark::ToolUse { id: "toolu_a".into(), bash: false, last: false }, "{command}");
    }
}

#[test]
fn should_mark_a_bash_wait_when_a_sleep_is_part_of_a_longer_command() {
    for command in ["sleep 60 && cargo test", "cargo nextest run", "sleep", "sleep 5ms", "sleepy 10"] {
        assert_eq!(bash_use(command)[0], Mark::ToolUse { id: "toolu_a".into(), bash: true, last: false }, "{command}");
    }
}
