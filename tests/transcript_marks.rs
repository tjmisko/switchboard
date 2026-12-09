mod common;

use serde_json::json;
use switchboard::{
    claude::transcript::{call_details, entries, lines},
    model::bursts::{Entry, Mark},
};

fn read(name: &str, rows: &[serde_json::Value]) -> Vec<Entry> {
    let path = common::scratch(format!(
        "switchboard-marks-{name}-{}.jsonl",
        std::process::id()
    ));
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
    let got = read(
        "uses",
        &[
            json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
                {"type": "tool_use", "id": "toolu_a", "name": "Bash", "input": {}},
                {"type": "tool_use", "id": "toolu_b", "name": "Read", "input": {}},
                {"type": "tool_use", "id": "toolu_c", "name": "SubagentHandback", "input": {}},
            ]}}),
        ],
    );
    assert_eq!(
        marks(&got),
        vec![
            Mark::ToolUse {
                id: "toolu_a".into(),
                bash: true,
                last: false
            },
            Mark::ToolUse {
                id: "toolu_b".into(),
                bash: false,
                last: false
            },
            Mark::ToolUse {
                id: "toolu_c".into(),
                bash: false,
                last: true
            },
            Mark::Model,
        ]
    );
    assert_eq!(got[0].at, 1_794_909_600_000);
}

#[test]
fn should_mark_a_turn_end_when_the_assistant_stops_with_end_turn() {
    let got = read(
        "end",
        &[
            json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "end_turn", "content": [{"type": "text", "text": "done"}]}}),
        ],
    );
    assert_eq!(marks(&got), vec![Mark::TurnEnd]);
}

#[test]
fn should_read_the_background_task_id_when_the_result_carries_one() {
    let got = read(
        "bg",
        &[json!({"type": "user", "timestamp": T,
        "toolUseResult": {"backgroundTaskId": "b34lyf0m4"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "Command running in background with ID: b34lyf0m4. Output is being written to: /x"}]}})],
    );
    assert_eq!(
        marks(&got),
        vec![Mark::ToolResult {
            id: "toolu_a".into(),
            background: Some("b34lyf0m4".into())
        }]
    );
}

#[test]
fn should_read_the_background_task_id_from_text_when_a_call_times_out_into_the_background() {
    let got = read(
        "timeout",
        &[json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "Command did not complete within its 600s timeout and was moved to the background (ID: ba1z6fbb5). Output is being written to: /x"}]}})],
    );
    assert_eq!(
        marks(&got),
        vec![Mark::ToolResult {
            id: "toolu_a".into(),
            background: Some("ba1z6fbb5".into())
        }]
    );
}

#[test]
fn should_not_read_a_background_id_when_command_output_merely_mentions_one() {
    let got = read(
        "echo",
        &[json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "log: Command running in background with ID: zzz"}]}})],
    );
    assert_eq!(
        marks(&got),
        vec![Mark::ToolResult {
            id: "toolu_a".into(),
            background: None
        }]
    );
}

#[test]
fn should_mark_inbound_and_task_done_when_a_notification_arrives_as_a_user_message() {
    let got = read(
        "notify",
        &[json!({"type": "user", "timestamp": T,
        "message": {"content": "<task-notification>\n<task-id>bcywmi9qd</task-id>\n<status>completed</status>"}})],
    );
    assert_eq!(
        marks(&got),
        vec![
            Mark::Inbound,
            Mark::TaskDone {
                task: "bcywmi9qd".into()
            }
        ]
    );
}

#[test]
fn should_mark_task_done_when_a_queued_command_attachment_carries_a_notification() {
    let got = read(
        "queued",
        &[json!({"type": "attachment", "timestamp": T,
        "attachment": {"type": "queued_command", "prompt": "<task-notification>\n<task-id>bcywmi9qd</task-id>"}})],
    );
    assert_eq!(
        marks(&got),
        vec![Mark::TaskDone {
            task: "bcywmi9qd".into()
        }]
    );
}

#[test]
fn should_mark_task_done_when_a_queue_operation_enqueues_a_notification() {
    let got = read(
        "enqueue",
        &[
            json!({"type": "queue-operation", "operation": "enqueue", "timestamp": T,
        "content": "<task-notification>\n<task-id>bcywmi9qd</task-id>"}),
        ],
    );
    assert_eq!(
        marks(&got),
        vec![Mark::TaskDone {
            task: "bcywmi9qd".into()
        }]
    );
}

#[test]
fn should_not_mark_task_done_when_a_tool_result_mentions_a_task_id() {
    let got = read(
        "result-task",
        &[json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "<task-id>abc</task-id>"}]}})],
    );
    assert_eq!(
        marks(&got),
        vec![Mark::ToolResult {
            id: "toolu_a".into(),
            background: None
        }]
    );
}

#[test]
fn should_mark_nothing_when_a_line_has_no_timestamp() {
    let got = read(
        "untimed",
        &[
            json!({"type": "ai-title", "aiTitle": "x", "sessionId": "s"}),
            json!({"type": "assistant", "message": {"stop_reason": "end_turn"}}),
        ],
    );
    assert!(got.is_empty());
}

#[test]
fn should_mark_only_activity_when_a_timestamped_line_is_unrelated_or_has_a_bad_tool_id() {
    let got = read(
        "noise",
        &[
            json!({"type": "attachment", "timestamp": T, "attachment": {"type": "prompt_snapshot"}}),
            json!({"type": "user", "timestamp": T, "message": {"content": [{"type": "tool_result", "tool_use_id": "bad id!", "content": ""}]}}),
        ],
    );
    assert_eq!(marks(&got), vec![Mark::Activity, Mark::Activity]);
}

#[test]
fn should_mark_plain_activity_when_a_timestamped_line_carries_no_other_mark() {
    let got = read(
        "seen",
        &[json!({"type": "system", "timestamp": T, "subtype": "turn_duration"})],
    );
    assert_eq!(marks(&got), vec![Mark::Activity]);
}

fn bash_use(command: &str) -> Vec<Mark> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    marks(&read(
        &format!("sleep-{n}"),
        &[
            json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": "toolu_a", "name": "Bash", "input": {"command": command}}]}}),
        ],
    ))
}

#[test]
fn should_not_mark_a_bash_wait_when_the_command_is_only_a_sleep() {
    for command in ["sleep 1500", "  sleep 30s ", "sleep 2m", "sleep 0.5"] {
        assert_eq!(
            bash_use(command)[0],
            Mark::ToolUse {
                id: "toolu_a".into(),
                bash: false,
                last: false
            },
            "{command}"
        );
    }
}

#[test]
fn should_mark_a_bash_wait_when_a_sleep_is_part_of_a_longer_command() {
    for command in [
        "sleep 60 && cargo test",
        "cargo nextest run",
        "sleep",
        "sleep 5ms",
        "sleepy 10",
    ] {
        assert_eq!(
            bash_use(command)[0],
            Mark::ToolUse {
                id: "toolu_a".into(),
                bash: true,
                last: false
            },
            "{command}"
        );
    }
}

fn details_of(
    name: &str,
    rows: &[serde_json::Value],
) -> Vec<(String, switchboard::transcript::CallDetail)> {
    let path = common::scratch(format!(
        "switchboard-marks-{name}-{}.jsonl",
        std::process::id()
    ));
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(&path, text).unwrap();
    let mut out = Vec::new();
    lines(&path, 0, |value| out.extend(call_details(&value)));
    out
}

fn bash_row(id: &str, input: serde_json::Value) -> serde_json::Value {
    json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": id, "name": "Bash", "input": input}]}})
}

#[test]
fn should_carry_command_description_and_category_when_a_bash_call_has_input() {
    let got = details_of(
        "detail",
        &[bash_row(
            "toolu_a",
            json!({"command": "cd x && cargo test -p foo", "description": "Run tests"}),
        )],
    );
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, "toolu_a");
    assert_eq!(got[0].1.command, "cd x && cargo test -p foo");
    assert_eq!(got[0].1.description, "Run tests");
    assert_eq!(got[0].1.category, "cargo test");
}

#[test]
fn should_truncate_command_to_300_and_description_to_200_chars_when_they_are_longer() {
    let command = format!("echo {}", "é".repeat(400));
    let description = "d".repeat(500);
    let got = details_of(
        "clip",
        &[bash_row(
            "toolu_a",
            json!({"command": command, "description": description}),
        )],
    );
    assert_eq!(got[0].1.command.chars().count(), 300);
    assert_eq!(got[0].1.description.chars().count(), 200);
    assert!(got[0].1.command.starts_with("echo ééé"));
}

#[test]
fn should_redact_every_environment_assignment_value_when_the_command_has_them() {
    let got = details_of(
        "redact",
        &[bash_row(
            "toolu_a",
            json!({"command":
        "API_TOKEN=abc123 FOO='a b' BAR=$(cat key) cargo build && X=1 make"}),
        )],
    );
    assert_eq!(
        got[0].1.command,
        "API_TOKEN=… FOO=… BAR=… cargo build && X=… make"
    );
    assert_eq!(got[0].1.category, "cargo build");
}

#[test]
fn should_leave_flags_and_quoted_text_alone_when_they_only_contain_an_equals_sign() {
    let got = details_of(
        "keep",
        &[bash_row(
            "toolu_a",
            json!({"command": "git commit -m \"a=b\" --author=me && 1=2"}),
        )],
    );
    assert_eq!(got[0].1.command, "git commit -m \"a=b\" --author=me && 1=2");
}

#[test]
fn should_redact_the_secret_before_truncating_when_it_sits_near_the_cut() {
    let command = format!("{} SECRET=hunter2hunter2", "a".repeat(285));
    let got = details_of(
        "redact-cut",
        &[bash_row("toolu_a", json!({"command": command}))],
    );
    assert!(!got[0].1.command.contains("hunter"));
}

#[test]
fn should_give_empty_text_when_the_bash_input_is_missing_or_not_a_string() {
    let got = details_of(
        "odd",
        &[
            bash_row("toolu_a", json!({})),
            bash_row("toolu_b", json!({"command": 5, "description": ["x"]})),
        ],
    );
    assert_eq!(got.len(), 2);
    assert!(
        got.iter()
            .all(|(_, d)| d.command.is_empty() && d.description.is_empty() && d.category == "?")
    );
}

#[test]
fn should_give_no_details_when_the_call_is_a_bare_sleep_or_not_bash() {
    let got = details_of(
        "none",
        &[
            json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
                {"type": "tool_use", "id": "toolu_a", "name": "Bash", "input": {"command": "sleep 30"}},
                {"type": "tool_use", "id": "toolu_b", "name": "Read", "input": {"command": "cargo test"}},
                {"type": "tool_use", "id": "bad id", "name": "Bash", "input": {"command": "ls"}},
            ]}}),
        ],
    );
    assert!(got.is_empty());
}

fn redacted(name: &str, command: &str) -> String {
    details_of(name, &[bash_row("toolu_a", json!({"command": command}))])[0]
        .1
        .command
        .clone()
}

#[test]
fn should_redact_assignments_when_they_sit_inside_quotes_or_after_separators() {
    assert_eq!(
        redacted("q1", "bash -c \"API_TOKEN=abc123 ./run\""),
        "bash -c \"API_TOKEN=… ./run\""
    );
    assert_eq!(redacted("q2", "ssh h 'KEY=x cmd'"), "ssh h 'KEY=… cmd'");
    assert_eq!(redacted("q3", "ls;KEY=x cmd"), "ls;KEY=… cmd");
    assert_eq!(redacted("q4", "(KEY=x cmd)"), "(KEY=… cmd)");
    assert_eq!(redacted("q5", "echo \"A=b\" && ls"), "echo \"A=b\" && ls");
    assert_eq!(
        redacted("q6", "echo \"MY_SECRET=b\" && ls"),
        "echo \"MY_SECRET=…\" && ls"
    );
}

#[test]
fn should_redact_secret_flag_values_when_the_flag_name_looks_secret() {
    assert_eq!(
        redacted("f1", "tool --token=abc --password='a b' --api-key=zz run"),
        "tool --token=… --password=… --api-key=… run"
    );
    assert_eq!(
        redacted("f2", "git commit --author=me --release=1"),
        "git commit --author=me --release=1"
    );
}

#[test]
fn should_redact_authorization_headers_and_bearer_tokens_when_curl_sends_them() {
    assert_eq!(
        redacted("h1", "curl -H \"Authorization: Bearer sk-abc\" https://x"),
        "curl -H \"Authorization:…\" https://x"
    );
    assert_eq!(
        redacted("h2", "curl -H 'authorization: token abc' x"),
        "curl -H 'authorization:…' x"
    );
    assert_eq!(
        redacted("h3", "echo Bearer sk-abc | wc"),
        "echo Bearer …| wc".replace("…|", "… |")
    );
}

#[test]
fn should_strip_url_credentials_when_the_url_has_userinfo() {
    assert_eq!(
        redacted("u1", "git clone https://user:tok@host/repo.git"),
        "git clone https://…@host/repo.git"
    );
    assert_eq!(
        redacted("u2", "curl https://host/a@b"),
        "curl https://host/a@b"
    );
}

#[test]
fn should_not_panic_when_redacting_odd_input() {
    for command in [
        "--token=",
        "Bearer ",
        "authorization:",
        "://",
        "://@",
        "\"A=",
        "(A=",
        "İ Bearer x",
        "--",
        "--=x",
    ] {
        let _ = redacted("odd-redact", command);
    }
}
