mod common;

use serde_json::json;
use std::{collections::HashMap, path::PathBuf, time::Duration};
use switchboard::{
    Harness,
    config::resolve_summarize,
    model::live::LiveView,
    summary::{self, Ended, Record},
};

fn dir(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-summary-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_lines(path: &std::path::Path, lines: &[serde_json::Value]) {
    let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(path, text).unwrap();
}

fn claude_lines() -> Vec<serde_json::Value> {
    vec![
        json!({"type": "user", "message": {"role": "user", "content": "Please fix the flaky focus test in the navigation suite and explain what was wrong with it."}}),
        json!({"type": "assistant", "message": {"content": [
            {"type": "thinking", "thinking": "private reasoning"},
            {"type": "text", "text": "The test raced the compositor event. I made it wait for the confirmation before asserting."},
            {"type": "tool_use", "name": "Bash", "input": {"command": "cargo test"}}]}}),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": "secret tool output"}]}}),
        json!({"type": "user", "isMeta": true, "message": {"content": "meta line"}}),
        json!({"type": "assistant", "isSidechain": true, "message": {"content": [{"type": "text", "text": "subagent chatter"}]}}),
        json!({"type": "user", "message": {"content": "<command-name>/clear</command-name>"}}),
    ]
}

#[test]
fn should_keep_only_user_and_assistant_prose_when_digesting_a_claude_transcript() {
    let path = dir("claude").join("s.jsonl");
    write_lines(&path, &claude_lines());
    let text = summary::digest(Harness::Claude, &path).unwrap();
    assert!(text.starts_with("User: Please fix the flaky focus test"));
    assert!(text.contains("Assistant: The test raced the compositor event."));
    for absent in [
        "private reasoning",
        "cargo test",
        "secret tool output",
        "meta line",
        "subagent chatter",
        "command-name",
    ] {
        assert!(!text.contains(absent), "{absent} leaked into the digest");
    }
}

#[test]
fn should_read_message_items_when_digesting_a_codex_rollout() {
    let path = dir("codex").join("rollout.jsonl");
    write_lines(
        &path,
        &[
            json!({"type": "session_meta", "payload": {"id": "x"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>cwd</environment_context>"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Add a retry with backoff to the history writer so a locked database does not drop records."}]}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{}"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Added a bounded retry and a test that holds the lock for one attempt. The writer now logs each failed attempt once."}]}}),
        ],
    );
    let text = summary::digest(Harness::Codex, &path).unwrap();
    assert!(text.starts_with("User: Add a retry with backoff"));
    assert!(text.contains("Assistant: Added a bounded retry"));
    assert!(!text.contains("environment_context"));
}

#[test]
fn should_give_no_digest_when_the_session_has_no_user_prose() {
    let path = dir("thin").join("s.jsonl");
    write_lines(
        &path,
        &[
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "x".repeat(400)}]}}),
        ],
    );
    assert_eq!(summary::digest(Harness::Claude, &path), None);
    write_lines(
        &path,
        &[json!({"type": "user", "message": {"content": "hi"}})],
    );
    assert_eq!(summary::digest(Harness::Claude, &path), None);
    assert_eq!(summary::digest(Harness::Pi, &path), None);
}

#[test]
fn should_drop_the_middle_and_keep_both_ends_when_the_session_is_over_the_budget() {
    let path = dir("long").join("s.jsonl");
    let mut lines =
        vec![json!({"type": "user", "message": {"content": "FIRST prompt of the day"}})];
    for n in 0..400 {
        lines.push(json!({"type": "assistant", "message": {"content": [{"type": "text", "text": format!("é{n} {}", "word ".repeat(100))}]}}));
    }
    lines.push(json!({"type": "user", "message": {"content": "LAST prompt of the day"}}));
    write_lines(&path, &lines);
    let text = summary::digest(Harness::Claude, &path).unwrap();
    assert!(text.len() < 50 * 1024, "{} bytes", text.len());
    assert!(text.contains("FIRST prompt") && text.contains("LAST prompt"));
    assert!(text.contains("middle of the session omitted"));
}

#[test]
fn should_read_the_json_object_when_the_command_wraps_it_in_a_code_fence() {
    let record = summary::parse("Here you go:\n```json\n{\"name\": \"Fix focus test\", \"description\": \"Fixed a race.\", \"tasks\": [\"find race\", \"\", 3, \"fix\"], \"summary\": \"Done.\"}\n```").unwrap();
    assert_eq!(
        record,
        Record {
            name: "Fix focus test".into(),
            description: "Fixed a race.".into(),
            tasks: vec!["find race".into(), "fix".into()],
            summary: "Done.".into(),
        }
    );
}

#[test]
fn should_use_the_text_as_description_and_summary_when_the_command_prints_no_json() {
    let record =
        summary::parse("\nFixed a race in the focus test.\nIt now waits for the event.\n").unwrap();
    assert_eq!(record.description, "Fixed a race in the focus test.");
    assert_eq!(
        record.summary,
        "Fixed a race in the focus test.\nIt now waits for the event."
    );
    assert!(record.name.is_empty() && record.tasks.is_empty());
}

#[test]
fn should_give_no_record_when_the_command_prints_nothing_usable() {
    assert_eq!(summary::parse("  \n"), None);
    assert_eq!(summary::parse("{}"), None);
    assert_eq!(summary::parse("{\"name\": 4}"), None);
}

#[test]
fn should_bound_every_field_when_the_command_prints_oversized_values() {
    let tasks: Vec<String> = (0..40).map(|n| format!("task {n}")).collect();
    let record = summary::parse(
        &json!({"name": "n".repeat(500), "tasks": tasks, "summary": "s".repeat(9000)}).to_string(),
    )
    .unwrap();
    assert_eq!(record.name.chars().count(), 81);
    assert_eq!(record.tasks.len(), 12);
    assert_eq!(record.summary.chars().count(), 2001);
}

#[test]
fn should_serve_a_stored_record_under_its_session_id_and_skip_foreign_files() {
    let dir = dir("store");
    let record = Record {
        name: "A".into(),
        description: "B".into(),
        tasks: vec!["C".into()],
        summary: "D".into(),
    };
    let path = summary::store(&dir, "0b1c-session_1", &record, 42).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    #[cfg(not(unix))]
    assert!(path.is_file());
    std::fs::write(dir.join("notes.txt"), "x").unwrap();
    std::fs::write(dir.join("broken.json"), "{").unwrap();
    std::fs::write(dir.join("list.json"), "[]").unwrap();
    let served = summary::served(&dir);
    assert_eq!(
        served,
        json!({"sessions": {"0b1c-session_1": {"name": "A", "description": "B", "tasks": ["C"], "summary": "D", "generated_at": 42}}})
    );
    assert!(summary::store(&dir, "../escape", &record, 1).is_err());
    assert_eq!(
        summary::served(&dir.join("missing")),
        json!({"sessions": {}})
    );
}

fn view(sessions: &[(i32, Option<&str>)]) -> LiveView {
    use switchboard::model::{agents::AgentKey, live::Target, status::Status};
    LiveView {
        targets: sessions
            .iter()
            .map(|(serial, session)| Target {
                key: AgentKey::Reported {
                    serial: *serial as _,
                },
                location: None,
                title: String::new(),
                project: String::new(),
                session: session.map(str::to_owned),
                observed_at: 0,
                status: Status::Unknown,
                suspended: false,
                status_since: 0,
                harness: Harness::Claude,
                cwd: Some(PathBuf::from("/work")),
                children: 0,
                children_seen: 0,
                place: None,
                provider: None,
                model: None,
                subagents: Vec::new(),
                waiting_on: Vec::new(),
                services: Vec::new(),
                parent: None,
            })
            .collect(),
        ..LiveView::default()
    }
}

#[test]
fn should_report_a_session_once_when_its_agent_ends_or_moves_to_another_session() {
    let mut seen = HashMap::new();
    assert!(
        summary::ended(
            &mut seen,
            &view(&[(1, Some("a")), (2, Some("b")), (3, None)])
        )
        .is_empty()
    );
    assert!(summary::ended(&mut seen, &view(&[(1, Some("a")), (2, Some("b"))])).is_empty());
    let gone = summary::ended(&mut seen, &view(&[(1, Some("c")), (3, Some("b"))]));
    assert_eq!(
        gone,
        [Ended {
            session: "a".into(),
            harness: Harness::Claude,
            cwd: Some("/work".into())
        }]
    );
    assert!(summary::ended(&mut seen, &view(&[(1, Some("c")), (3, Some("b"))])).is_empty());
    let gone: Vec<_> = summary::ended(&mut seen, &view(&[]))
        .into_iter()
        .map(|e| e.session)
        .collect();
    assert_eq!(gone, ["b", "c"]);
}

#[test]
fn should_take_the_command_from_the_environment_before_the_file_and_treat_off_as_none() {
    let file = "record history\nsummarize claude -p --model haiku  # cheap\n";
    assert_eq!(
        resolve_summarize(Some(file), None).unwrap().as_deref(),
        Some("claude -p --model haiku")
    );
    assert_eq!(
        resolve_summarize(Some(file), Some("my-stub"))
            .unwrap()
            .as_deref(),
        Some("my-stub")
    );
    assert_eq!(resolve_summarize(Some(file), Some("off")).unwrap(), None);
    assert_eq!(resolve_summarize(Some(file), Some("")).unwrap(), None);
    assert_eq!(resolve_summarize(None, None).unwrap(), None);
    assert_eq!(
        resolve_summarize(Some("summarize off\n"), None).unwrap(),
        None
    );
    assert!(resolve_summarize(Some("summarize a\nsummarize b\n"), None).is_err());
}

#[tokio::test]
async fn should_pass_the_prompt_on_stdin_and_mark_the_child_when_running_the_command() {
    let dir = dir("run");
    let out = summary::run_command(
        "printf '%s|%s|' \"$SWITCHBOARD_SUMMARY\" \"$SWITCHBOARD_SESSION_ID\"; cat; pwd",
        "the prompt\n".into(),
        &[("SWITCHBOARD_SESSION_ID", "abc".into())],
        &dir,
        Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        format!(
            "1|abc|the prompt\n{}\n",
            dir.canonicalize().unwrap().display()
        )
    );
}

#[tokio::test]
async fn should_not_fail_when_the_command_never_reads_a_large_prompt() {
    let out = summary::run_command(
        "echo stub",
        "x".repeat(1 << 20),
        &[],
        &dir("stub"),
        Duration::from_secs(10),
    )
    .await
    .unwrap();
    assert_eq!(out, "stub\n");
}

#[tokio::test]
async fn should_fail_when_the_command_exits_nonzero() {
    let error = summary::run_command(
        "echo partial; exit 3",
        String::new(),
        &[],
        &dir("fail"),
        Duration::from_secs(10),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("command failed"), "{error}");
}

#[tokio::test]
async fn should_kill_the_command_and_its_children_when_it_runs_past_the_timeout() {
    let dir = dir("timeout");
    let started = std::time::Instant::now();
    let error = summary::run_command(
        "(sleep 30; touch survived) & sleep 30",
        String::new(),
        &[],
        &dir,
        Duration::from_millis(300),
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("timed out"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(5));
    let pids = std::process::Command::new("pgrep")
        .args(["-f", "touch survived"])
        .output()
        .unwrap();
    assert!(
        pids.stdout.is_empty(),
        "a child of the command outlived the timeout"
    );
}

#[tokio::test]
async fn should_store_a_record_once_and_skip_the_command_while_the_record_is_newer_than_the_transcript()
 {
    let mut env = common::env::lock();
    let root = dir("end-to-end");
    let projects = root.join("projects");
    std::fs::create_dir_all(projects.join("-work")).unwrap();
    write_lines(&projects.join("-work/sess-1.jsonl"), &claude_lines());
    // SAFETY: nothing in this binary reads the environment outside std, and `env` keeps other
    // tests from changing it. summarize awaits its spawn_blocking reads before `env` drops.
    unsafe { env.set("SWITCHBOARD_CLAUDE_PROJECTS", &projects) };
    let store = root.join("summaries");
    let job = Ended {
        session: "sess-1".into(),
        harness: Harness::Claude,
        cwd: Some("/work".into()),
    };
    let command = "grep -c 'flaky focus test' > seen-prompt; printf '{\"name\":\"Fix %s\",\"description\":\"%s\"}' \"$SWITCHBOARD_SESSION_ID\" \"$SWITCHBOARD_HARNESS\"; echo x >> runs";
    let record = summary::summarize(command, &job, &store, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (record.name.as_str(), record.description.as_str()),
        ("Fix sess-1", "claude")
    );
    assert_eq!(
        std::fs::read_to_string(store.join("seen-prompt"))
            .unwrap()
            .trim(),
        "1"
    );
    assert_eq!(
        summary::served(&store)["sessions"]["sess-1"]["name"],
        "Fix sess-1"
    );
    assert_eq!(
        summary::summarize(command, &job, &store, false)
            .await
            .unwrap(),
        None
    );
    assert_eq!(std::fs::read_to_string(store.join("runs")).unwrap(), "x\n");
    assert!(
        summary::summarize(command, &job, &store, true)
            .await
            .unwrap()
            .is_some()
    );
    let missing = Ended {
        session: "nope".into(),
        ..job.clone()
    };
    assert_eq!(
        summary::summarize(command, &missing, &store, false)
            .await
            .unwrap(),
        None
    );
    // SAFETY: as above.
    unsafe { env.set("SWITCHBOARD_PI_SESSIONS", root.join("pi-sessions")) };
    let pi = Ended {
        harness: Harness::Pi,
        ..job
    };
    assert_eq!(
        summary::summarize(command, &pi, &store, false)
            .await
            .unwrap(),
        None
    );
}
