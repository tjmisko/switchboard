use switchboard::{
    events::{Action, EventKind},
    harness::Harness,
    hook::{self, Ancestor},
    process::ProcessKey,
};
use serde_json::json;

#[test]
fn whitelist_provider_payload_and_keep_call_ownership() {
    let payload = json!({"session_id":"test", "agent_id":"child", "tool_name":"AskUserQuestion", "tool_use_id":"call",
        "prompt":"PRIVATE PROMPT", "tool_input":{"secret":"PRIVATE INPUT"}, "tool_response":"PRIVATE RESPONSE"});
    let record = hook::parse(&payload, "PreToolUse", None, 10).unwrap();
    let bytes = switchboard::wire::encode(&record).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE"));
    let EventKind::Hook(h) = record.kind else {
        panic!()
    };
    assert_eq!(h.action, Action::AttentionRaise);
    assert_eq!(h.writer, "child");
    assert_eq!(h.correlation.as_deref(), Some("call"));
    assert!(h.user_input);
    assert!(hook::parse(&payload, "Unrecognized", None, 10).is_none());
}

#[test]
fn emitter_drains_large_input_and_stays_silent_without_a_daemon() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    for input in [vec![b'x'; 128 * 1024], br#"{"session_id":"test"}"#.to_vec()] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_switchboard-hook"))
            .args(["claude", "RunStart"])
            .env(
                "SWITCHBOARD_RUNTIME_DIR",
                format!("/tmp/switchboard-missing-{}", std::process::id()),
            )
            .env("HOME", std::env::temp_dir())
            .env("XDG_CONFIG_HOME", std::env::temp_dir())
            .env_remove("SWITCHBOARD_PROJECTS")
            .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&input).unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
    }
}

fn parsed(payload: serde_json::Value, event: &str) -> Option<switchboard::events::Hook> {
    match hook::parse(&payload, event, None, 10)?.kind {
        EventKind::Hook(h) => Some(h),
        _ => None,
    }
}

#[test]
fn should_emit_tool_start_with_call_and_tool_when_codex_runs_a_tool() {
    let h = parsed(
        json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"call", "tool_input":{"command":"PRIVATE"}, "turn_id":"t"}),
        "PreToolUse",
    )
    .unwrap();
    assert_eq!(h.action, Action::ToolStart);
    assert_eq!(h.correlation.as_deref(), Some("call"));
    assert_eq!(h.tool.as_deref(), Some("Bash"));
    assert!(!h.user_input);
}

#[test]
fn should_drop_tool_start_when_call_id_is_missing() {
    assert!(parsed(json!({"session_id":"s", "tool_name":"Bash"}), "PreToolUse").is_none());
}

#[test]
fn should_keep_tool_name_when_permission_request_has_no_call_id() {
    let h = parsed(
        json!({"session_id":"s", "tool_name":"Bash"}),
        "PermissionRequest",
    )
    .unwrap();
    assert_eq!(h.action, Action::AttentionRaise);
    assert_eq!(h.correlation, None);
    assert_eq!(h.tool.as_deref(), Some("Bash"));
}

#[test]
fn should_end_the_run_when_codex_reports_an_interrupt() {
    let h = parsed(json!({"session_id":"s", "turn_id":"t"}), "Interrupt").unwrap();
    assert_eq!(h.action, Action::RunEnd);
    assert_eq!(h.correlation, None);
}

#[test]
fn should_clear_attention_when_pi_resolves_a_dialog() {
    let h = parsed(
        json!({"session_id":"s", "tool_use_id":"pi-dialog"}),
        "PermissionResolved",
    )
    .unwrap();
    assert_eq!(h.action, Action::AttentionClear);
    assert_eq!(h.correlation.as_deref(), Some("pi-dialog"));
}

#[test]
fn should_not_set_a_label_when_session_name_is_empty() {
    let h = parsed(json!({"session_id":"s", "session_name":""}), "SessionStart").unwrap();
    assert_eq!(h.label, None);
}

#[test]
fn should_bound_tool_name_when_provider_sends_a_huge_one() {
    let h = parsed(
        json!({"session_id":"s", "tool_name":"x".repeat(5000)}),
        "PermissionRequest",
    )
    .unwrap();
    assert_eq!(h.tool.unwrap().len(), 64);
}

fn hooks_of(events: Vec<switchboard::events::Event>) -> Vec<switchboard::events::Hook> {
    events
        .into_iter()
        .map(|e| match e.kind {
            EventKind::Hook(h) => h,
            _ => panic!(),
        })
        .collect()
}

#[test]
fn should_clear_a_permission_red_when_the_call_fails() {
    use switchboard::spans::Spans;
    let payload =
        json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1", "is_interrupt":false});
    let hooks = hooks_of(hook::parse_all(&payload, "PostToolUseFailure", None, 30));
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].action, Action::AttentionClear);
    assert_eq!(hooks[0].correlation.as_deref(), Some("c1"));
    let pre = json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1"});
    let mut spans = Spans::default();
    let mut feed = |event: &str, payload: &serde_json::Value, at| {
        for h in hooks_of(hook::parse_all(payload, event, None, at)) {
            spans.apply(&h, at);
        }
    };
    feed("PreToolUse", &pre, 10);
    feed("PermissionRequest", &pre, 20);
    feed("PostToolUseFailure", &payload, 30);
    assert!(spans.attention.iter().all(|s| s.end.is_some()));
}

#[test]
fn should_end_the_run_when_a_tool_is_interrupted() {
    use switchboard::spans::Spans;
    let pre = json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1"});
    let fail =
        json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1", "is_interrupt":true});
    let hooks = hooks_of(hook::parse_all(&fail, "PostToolUseFailure", None, 30));
    let actions: Vec<_> = hooks.iter().map(|h| h.action.clone()).collect();
    assert_eq!(actions, vec![Action::AttentionClear, Action::RunEnd]);
    assert_eq!(hooks[1].correlation, None);
    assert_eq!(hooks[1].writer, "");
    let mut spans = Spans::default();
    let mut feed = |event: &str, payload: &serde_json::Value, at| {
        for h in hooks_of(hook::parse_all(payload, event, None, at)) {
            spans.apply(&h, at);
        }
    };
    let prompt = json!({"session_id":"s"});
    feed("UserPromptSubmit", &prompt, 5);
    feed("PreToolUse", &pre, 10);
    feed("PermissionRequest", &pre, 20);
    feed("PostToolUseFailure", &fail, 30);
    assert!(spans.attention.iter().all(|s| s.end.is_some()));
    assert_eq!(spans.status(), 2);
    let sub = json!({"session_id":"s", "agent_id":"a1", "tool_use_id":"c2", "is_interrupt":true});
    let hooks = hooks_of(hook::parse_all(&sub, "PostToolUseFailure", None, 40));
    assert_eq!(hooks[1].action, Action::RunEnd);
    assert_eq!(hooks[1].correlation, None);
    assert_eq!(hooks[1].writer, "");
}

fn ancestor(pid: i32, comm: &str, tty_nr: i32, app_server: bool) -> Ancestor {
    Ancestor {
        key: ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        },
        comm: comm.to_owned(),
        tty_nr,
        app_server,
    }
}

#[test]
fn should_bind_to_the_inner_claude_when_an_outer_claudes_shell_spawned_it() {
    let chain = vec![
        ancestor(40, "switchboard-hook", 0, false),
        ancestor(30, "claude", 1, false),
        ancestor(20, "bash", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    let key = hook::pick_root(chain.into_iter(), Harness::Claude).unwrap();
    assert_eq!(key.pid, 30);
}

#[test]
fn should_return_none_when_the_nearest_harness_is_another_kind() {
    let chain = vec![
        ancestor(30, "codex", 1, false),
        ancestor(20, "bash", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    assert!(hook::pick_root(chain.into_iter(), Harness::Claude).is_none());
}

#[test]
fn should_fall_back_to_cwd_when_a_codex_app_server_is_an_ancestor() {
    let chain = vec![
        ancestor(30, "bash", 0, false),
        ancestor(20, "codex", 0, true),
        ancestor(10, "codex", 1, false),
    ];
    assert!(hook::pick_root(chain.into_iter(), Harness::Codex).is_none());
}

#[test]
fn should_still_find_a_root_through_sh_and_bash_wrappers() {
    let chain = vec![
        ancestor(40, "sh", 1, false),
        ancestor(30, "bash", 1, false),
        ancestor(20, "sh", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    let key = hook::pick_root(chain.into_iter(), Harness::Claude).unwrap();
    assert_eq!(key.pid, 10);
}

#[test]
fn should_not_bind_a_detached_inner_claudes_hook_to_the_outer_claude() {
    let chain = vec![
        ancestor(40, "switchboard-hook", 0, false),
        ancestor(30, "claude", 0, false),
        ancestor(20, "bash", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    let key = hook::pick_root(chain.into_iter(), Harness::Claude).unwrap();
    assert_eq!(key.pid, 30);
}
