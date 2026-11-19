mod common;

use serde_json::{Value, json};
use std::sync::Once;
use switchboard::hook;
use switchboard::model::events::{Background, EventKind, Hook};
use switchboard::model::spans::Spans;
use switchboard::model::status::Status;

static CONFIG: Once = Once::new();

fn configure() {
    CONFIG.call_once(|| {
        let path = common::scratch(format!("switchboard-server-background-{}.config", std::process::id()));
        std::fs::write(&path, "server zola serve\nwork tail -f\n").unwrap();
        // SAFETY: every test calls configure first, and Once holds the others until this returns.
        unsafe { std::env::set_var("SWITCHBOARD_CONFIG", &path) };
    });
}

fn parsed(payload: Value, event: &str) -> Hook {
    configure();
    let record = hook::parse(&payload, event, None, 10).unwrap();
    let decoded = switchboard::wire::decode(&switchboard::wire::encode(&record).unwrap()).unwrap();
    match decoded.kind {
        EventKind::Hook(h) => h,
        _ => panic!("not a hook"),
    }
}

fn shell(command: &str) -> Value {
    json!({"id":"b", "type":"shell", "status":"running", "command":command})
}

fn stop(tasks: Value) -> Hook {
    parsed(json!({"session_id":"s", "background_tasks": tasks}), "Stop")
}

fn status_after_stop(tasks: Value) -> Status {
    let mut spans = Spans::default();
    spans.apply(&parsed(json!({"session_id":"s"}), "UserPromptSubmit"), 1000);
    spans.apply(&stop(tasks), 2000);
    spans.status()
}

#[test]
fn should_show_idle_after_stop_when_the_only_background_task_is_a_server() {
    for command in ["npx astro dev --port 4391", "npm run dev", "vite", "nohup npm run dev > log 2>&1 &", "zola serve"] {
        assert_eq!(stop(json!([shell(command)])).background, Background::None, "{command}");
        assert_eq!(status_after_stop(json!([shell(command)])), Status::Idle, "{command}");
    }
}

#[test]
fn should_show_delegating_after_stop_when_a_background_task_is_not_a_server() {
    for command in ["cargo test --no-fail-fast", "npm run build", "zola build"] {
        assert_eq!(stop(json!([shell(command)])).background, Background::Shell, "{command}");
        assert_eq!(status_after_stop(json!([shell(command)])), Status::Delegating, "{command}");
    }
}

#[test]
fn should_show_delegating_after_stop_when_a_server_runs_beside_real_work() {
    let tasks = json!([shell("npx astro dev"), shell("cargo test")]);
    assert_eq!(stop(tasks.clone()).background, Background::Shell);
    assert_eq!(status_after_stop(tasks), Status::Delegating);
}

#[test]
fn should_count_a_default_server_as_background_when_a_work_prefix_matches() {
    let tasks = json!([shell("tail -f build.log")]);
    assert_eq!(stop(tasks.clone()).background, Background::Shell);
    assert_eq!(status_after_stop(tasks), Status::Delegating);
}

#[test]
fn should_show_idle_after_stop_when_a_compound_command_starts_a_server() {
    for command in ["cd ~/Projects/app && npx astro dev --port 4391", "npm run build && npm run dev", "(cd site && npm start)"] {
        assert_eq!(status_after_stop(json!([shell(command)])), Status::Idle, "{command}");
    }
}

#[test]
fn should_keep_firm_background_when_a_server_shell_runs_beside_a_subagent() {
    let tasks = json!([shell("npm run dev"), {"id":"a", "type":"subagent", "status":"running"}]);
    assert_eq!(stop(tasks).background, Background::Firm);
}
