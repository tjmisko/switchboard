mod common;

use serde_json::{Value, json};
use std::sync::Once;
use switchboard::{
    claude::transcript::{call_details, entries, lines},
    model::bursts::{Call, Entry, Mark, segment},
};

const T: &str = "2026-11-17T10:00:00.000Z";
const T_RESULT: &str = "2026-11-17T10:00:01.000Z";
const T_LATER: &str = "2026-11-17T10:30:00.000Z";

static CONFIG: Once = Once::new();

fn configure() {
    CONFIG.call_once(|| {
        let path = common::scratch(format!(
            "switchboard-server-calls-{}.config",
            std::process::id()
        ));
        std::fs::write(&path, "server zola serve\nwork npm run start\n").unwrap();
        // SAFETY: every test calls configure first, and Once holds the others until this returns.
        unsafe { std::env::set_var("SWITCHBOARD_CONFIG", &path) };
    });
}

fn read(
    name: &str,
    rows: &[Value],
) -> (
    Vec<Entry>,
    Vec<(String, switchboard::transcript::CallDetail)>,
) {
    configure();
    let path = common::scratch(format!(
        "switchboard-server-calls-{name}-{}.jsonl",
        std::process::id()
    ));
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(&path, text).unwrap();
    let (mut found, mut details) = (Vec::new(), Vec::new());
    lines(&path, 0, |value| {
        found.extend(entries(&value));
        details.extend(call_details(&value));
    });
    (found, details)
}

fn started(command: &str) -> Value {
    json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": "toolu_a", "name": "Bash", "input": {"command": command, "run_in_background": true}}]}})
}

fn backgrounded() -> Value {
    json!({"type": "user", "timestamp": T_RESULT, "toolUseResult": {"backgroundTaskId": "bgtask1"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "Command running in background with ID: bgtask1. Output is being written to: /x"}]}})
}

fn foreground_result() -> Value {
    json!({"type": "user", "timestamp": T_LATER,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "ok"}]}})
}

const NOW: i64 = 1_794_909_600_000 + 31 * 60_000;

#[test]
fn should_open_no_wait_and_no_call_when_a_backgrounded_command_is_a_server() {
    for command in [
        "npx astro dev",
        "npm run dev",
        "cd site && nohup npm run dev &",
        "zola serve",
    ] {
        let (found, details) = read("bg-server", &[started(command), backgrounded()]);
        let got = segment(&found, NOW);
        assert!(got.waits.is_empty(), "{command}");
        assert!(got.calls.is_empty(), "{command}");
        assert!(details.is_empty(), "{command}");
    }
}

#[test]
fn should_open_a_wait_and_a_call_when_a_backgrounded_command_is_not_a_server() {
    for command in ["cargo test", "npm run build", "npm run start"] {
        let (found, details) = read("bg-work", &[started(command), backgrounded()]);
        let got = segment(&found, NOW);
        assert_eq!(got.waits.len(), 1, "{command}");
        assert_eq!(
            got.calls,
            vec![Call {
                id: "toolu_a".into(),
                start: 1_794_909_600_000,
                end: None
            }],
            "{command}"
        );
        assert_eq!(details.len(), 1, "{command}");
    }
}

#[test]
fn should_record_no_wait_and_no_call_when_a_foreground_server_command_returns_late() {
    let (found, details) = read("fg-server", &[started("npm run dev"), foreground_result()]);
    let got = segment(&found, NOW + 60 * 60_000);
    assert!(got.waits.is_empty());
    assert!(got.calls.is_empty());
    assert!(details.is_empty());
}

#[test]
fn should_record_a_wait_and_a_call_when_a_foreground_command_returns_late() {
    let (found, details) = read("fg-work", &[started("cargo test"), foreground_result()]);
    let got = segment(&found, NOW + 60 * 60_000);
    assert_eq!(got.waits.len(), 1);
    assert_eq!(got.calls.len(), 1);
    assert_eq!(details.len(), 1);
}

#[test]
fn should_mark_the_use_as_not_bash_when_the_command_is_a_server() {
    let (found, _) = read("mark", &[started("astro dev")]);
    assert_eq!(
        found[0].mark,
        Mark::ToolUse {
            id: "toolu_a".into(),
            bash: false,
            last: false
        }
    );
}

#[test]
fn should_ignore_a_task_done_when_the_server_never_became_a_task() {
    let done = json!({"type": "user", "timestamp": T_LATER, "message": {"content": "<task-notification>\n<task-id>bgtask1</task-id>"}});
    let (found, _) = read("done", &[started("npm run dev"), backgrounded(), done]);
    let got = segment(&found, NOW);
    assert!(got.waits.is_empty() && got.calls.is_empty());
}
