mod common;

use serde_json::{Value, json};
use std::sync::Arc;
use switchboard::hook;
use switchboard::model::events::{EventKind, Hook};
use switchboard::model::spans::Spans;
use switchboard::model::status::Status;
use switchboard::model::tasks::Classifier;

fn parsed(payload: Value, event: &str) -> Hook {
    common::default_config();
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

fn status_after_stop(tasks: Value) -> Status {
    common::default_config();
    let mut spans = Spans::new(true);
    spans.classifier = Arc::new(Classifier {
        server: vec!["zola serve".into()],
        work: vec!["tail -f".into()],
    });
    spans.apply(&parsed(json!({"session_id":"s"}), "UserPromptSubmit"), 1000);
    for event in switchboard::claude::tasks::parse_all(
        &json!({"session_id":"s", "background_tasks": tasks}),
        "Stop",
        None,
        2000,
    ) {
        match event.kind {
            EventKind::Hook(h) => {
                spans.apply(&h, 2000);
            }
            EventKind::TaskSnapshot { tasks, .. } => spans.tasks.snapshot(&tasks, 2000),
            _ => {}
        }
    }
    spans.status()
}

#[test]
fn should_show_idle_after_stop_when_the_only_background_task_is_a_server() {
    for command in [
        "npx astro dev --port 4391",
        "npm run dev",
        "vite",
        "nohup npm run dev > log 2>&1 &",
        "zola serve",
    ] {
        assert_eq!(
            status_after_stop(json!([shell(command)])),
            Status::Idle,
            "{command}"
        );
    }
}

#[test]
fn should_show_waiting_after_stop_when_a_background_task_is_not_a_server() {
    for command in ["cargo test --no-fail-fast", "npm run build", "zola build"] {
        assert_eq!(
            status_after_stop(json!([shell(command)])),
            Status::Waiting,
            "{command}"
        );
    }
}

#[test]
fn should_show_waiting_after_stop_when_a_server_runs_beside_real_work() {
    let tasks = json!([
        {"id":"s1", "type":"shell", "status":"running", "command":"npx astro dev"},
        {"id":"s2", "type":"shell", "status":"running", "command":"cargo test"},
    ]);
    assert_eq!(status_after_stop(tasks), Status::Waiting);
}

#[test]
fn should_show_waiting_when_a_work_prefix_matches_a_default_server() {
    assert_eq!(
        status_after_stop(json!([shell("tail -f build.log")])),
        Status::Waiting
    );
}

#[test]
fn should_show_idle_after_stop_when_a_compound_command_starts_a_server() {
    for command in [
        "cd ~/Projects/app && npx astro dev --port 4391",
        "npm run build && npm run dev",
        "(cd site && npm start)",
    ] {
        assert_eq!(
            status_after_stop(json!([shell(command)])),
            Status::Idle,
            "{command}"
        );
    }
}

#[test]
fn should_show_idle_when_a_server_shell_runs_beside_a_stop_listed_subagent() {
    let tasks = json!([shell("npm run dev"), {"id":"t1", "type":"subagent", "status":"running"}]);
    assert_eq!(status_after_stop(tasks), Status::Idle);
}

fn claude_shell(command: &str) -> Vec<String> {
    let script = format!(
        "source /x/snapshot.sh 2>/dev/null || true && \\builtin shopt -u extglob 2>/dev/null || true && {{ \\builtin unalias -- 'which'; \\builtin unset -f -- 'which'; }} >/dev/null 2>&1 || true && {{ \\builtin unalias -- 'unsetenv'; \\builtin unset -f -- 'unsetenv'; }} >/dev/null 2>&1 || true && eval '{}' < /dev/null && pwd -P >| /tmp/cwd",
        command.replace('\'', "'\\''")
    );
    vec!["/bin/bash".into(), "-c".into(), script]
}

#[test]
fn should_read_the_command_when_a_claude_shell_wraps_it_in_eval() {
    use switchboard::process::shell_command;
    for command in [
        "cd ~/Projects/app && npx astro dev --port 4391",
        "echo 'a b' && npm run dev",
        "grep -r \"x y\" .",
        "",
    ] {
        assert_eq!(
            shell_command(&claude_shell(command)).as_deref(),
            Some(command),
            "{command}"
        );
    }
    let plain: Vec<String> = ["sh", "-c", "npm run dev"].map(String::from).into();
    assert_eq!(shell_command(&plain).as_deref(), Some("npm run dev"));
    let quoted: Vec<String> = ["bash", "-c", "eval \"npm run \\\"dev\\\"\" && true"]
        .map(String::from)
        .into();
    assert_eq!(shell_command(&quoted).as_deref(), Some("npm run \"dev\""));
}

#[test]
fn should_read_no_command_when_the_shell_has_no_script() {
    use switchboard::process::shell_command;
    for args in [
        vec![],
        vec!["bash".to_owned()],
        vec!["bash".to_owned(), "-c".to_owned()],
        vec!["bash".to_owned(), "script.sh".to_owned()],
    ] {
        assert_eq!(shell_command(&args), None, "{args:?}");
    }
}
