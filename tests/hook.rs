// Helpers for the Linux-only renamed-process tests are unused elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
use serde_json::json;
use switchboard::model::status::Status;
use switchboard::{
    harness::Harness,
    hook::{self, emit::Ancestor},
    model::events::{Action, EventKind},
    process::ProcessKey,
};

mod common;
use common::temp;
#[cfg(unix)]
use common::{Pty, Tool};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn parse(
    payload: &serde_json::Value,
    event: &str,
    key: Option<ProcessKey>,
    at: i64,
) -> Option<switchboard::model::events::Event> {
    common::default_config();
    hook::parse(payload, event, key, at)
}

fn parse_all(
    payload: &serde_json::Value,
    event: &str,
    key: Option<ProcessKey>,
    at: i64,
) -> Vec<switchboard::model::events::Event> {
    common::default_config();
    switchboard::adapter::hook_events(Harness::Claude, payload, event, key, at)
}

#[test]
fn whitelist_provider_payload_and_keep_call_ownership() {
    let payload = json!({"session_id":"test", "agent_id":"child", "tool_name":"AskUserQuestion", "tool_use_id":"call",
        "prompt":"PRIVATE PROMPT", "tool_input":{"secret":"PRIVATE INPUT"}, "tool_response":"PRIVATE RESPONSE"});
    let record = switchboard::adapter::hook_events(
        switchboard::Harness::Claude,
        &payload,
        "PreToolUse",
        None,
        10,
    )
    .remove(0);
    let bytes = switchboard::wire::encode(&record).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE"));
    let EventKind::Hook(h) = record.kind else {
        panic!()
    };
    assert_eq!(h.action, Action::AttentionRaise);
    assert_eq!(h.writer, "child");
    assert_eq!(h.correlation.as_deref(), Some("call"));
    assert!(h.user_input);
    assert!(parse(&payload, "Unrecognized", None, 10).is_none());
}

#[test]
fn emitter_drains_large_input_and_stays_silent_without_a_daemon() {
    common::default_config();
    for input in [vec![b'x'; 128 * 1024], br#"{"session_id":"test"}"#.to_vec()] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_switchboard-hook"))
            .args(["claude", "RunStart"])
            .env(
                "SWITCHBOARD_RUNTIME_DIR",
                format!("/tmp/switchboard-missing-{}", std::process::id()),
            )
            .env(
                "HOME",
                common::scratch_dir(format!("switchboard-env-home-{}", std::process::id())),
            )
            .env(
                "XDG_CONFIG_HOME",
                common::scratch_dir(format!("switchboard-env-home-{}", std::process::id())),
            )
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

fn parsed(payload: serde_json::Value, event: &str) -> Option<switchboard::model::events::Hook> {
    match parse(&payload, event, None, 10)?.kind {
        EventKind::Hook(h) => Some(h),
        _ => None,
    }
}

#[test]
fn should_emit_tool_start_with_call_and_tool_when_codex_runs_a_tool() {
    let h = parsed(
        json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"call", "tool_input":{"command":"PRIVATE"}, "turn_id":"t"}),
        "ToolStart",
    )
    .unwrap();
    assert_eq!(h.action, Action::ToolStart);
    assert_eq!(h.correlation.as_deref(), Some("call"));
    assert_eq!(h.tool.as_deref(), Some("Bash"));
    assert!(!h.user_input);
}

#[test]
fn should_drop_tool_start_when_call_id_is_missing() {
    assert!(parsed(json!({"session_id":"s", "tool_name":"Bash"}), "ToolStart").is_none());
}

#[test]
fn should_keep_tool_name_when_permission_request_has_no_call_id() {
    let h = parsed(
        json!({"session_id":"s", "tool_name":"Bash"}),
        "AttentionRaise",
    )
    .unwrap();
    assert_eq!(h.action, Action::AttentionRaise);
    assert_eq!(h.correlation, None);
    assert_eq!(h.tool.as_deref(), Some("Bash"));
}

fn adapted(
    harness: Harness,
    payload: serde_json::Value,
    event: &str,
) -> Vec<switchboard::model::events::Hook> {
    common::default_config();
    hooks_of(switchboard::adapter::hook_events(
        harness, &payload, event, None, 10,
    ))
}

#[test]
fn should_end_the_run_when_codex_reports_an_interrupt() {
    for event in ["RunInterrupted", "Interrupt"] {
        let h = adapted(
            Harness::Codex,
            json!({"session_id":"s", "turn_id":"t"}),
            event,
        )
        .remove(0);
        assert_eq!(h.action, Action::RunEnd, "{event}");
        assert_eq!(h.correlation, None, "{event}");
    }
}

#[test]
fn should_clear_attention_when_pi_or_opencode_resolves_a_dialog() {
    for harness in [Harness::Pi, Harness::Opencode] {
        for event in ["AttentionClear", "PermissionResolved"] {
            let payload = json!({"session_id":"s", "tool_use_id":"pi-dialog"});
            let h = adapted(harness, payload, event).remove(0);
            assert_eq!(h.action, Action::AttentionClear, "{event}");
            assert_eq!(h.correlation.as_deref(), Some("pi-dialog"), "{event}");
        }
    }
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
        "AttentionRaise",
    )
    .unwrap();
    assert_eq!(h.tool.unwrap().len(), 64);
}

fn hooks_of(
    events: Vec<switchboard::model::events::Event>,
) -> Vec<switchboard::model::events::Hook> {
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
    use switchboard::model::spans::Spans;
    let payload =
        json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1", "is_interrupt":false});
    let hooks = hooks_of(parse_all(&payload, "PostToolUseFailure", None, 30));
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].action, Action::AttentionClear);
    assert_eq!(hooks[0].correlation.as_deref(), Some("c1"));
    let pre = json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1"});
    let mut spans = Spans::default();
    let mut feed = |event: &str, payload: &serde_json::Value, at| {
        for h in hooks_of(parse_all(payload, event, None, at)) {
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
    use switchboard::model::spans::Spans;
    let pre = json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1"});
    let fail =
        json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1", "is_interrupt":true});
    let hooks = hooks_of(parse_all(&fail, "PostToolUseFailure", None, 30));
    let actions: Vec<_> = hooks.iter().map(|h| h.action.clone()).collect();
    assert_eq!(actions, vec![Action::AttentionClear, Action::RunEnd]);
    assert_eq!(hooks[1].correlation, None);
    assert_eq!(hooks[1].writer, "");
    let mut spans = Spans::default();
    let mut feed = |event: &str, payload: &serde_json::Value, at| {
        for h in hooks_of(parse_all(payload, event, None, at)) {
            spans.apply(&h, at);
        }
    };
    let prompt = json!({"session_id":"s"});
    feed("UserPromptSubmit", &prompt, 5);
    feed("PreToolUse", &pre, 10);
    feed("PermissionRequest", &pre, 20);
    feed("PostToolUseFailure", &fail, 30);
    assert!(spans.attention.iter().all(|s| s.end.is_some()));
    assert_eq!(spans.status(), Status::Idle);
    let sub = json!({"session_id":"s", "agent_id":"a1", "tool_use_id":"c2", "is_interrupt":true});
    let hooks = hooks_of(parse_all(&sub, "PostToolUseFailure", None, 40));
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
        args: Vec::new(),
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
    let key = hook::emit::pick_root(chain.into_iter(), Harness::Claude, &[]).unwrap();
    assert_eq!(key.pid, 30);
}

#[test]
fn should_return_none_when_the_nearest_harness_is_another_kind() {
    let chain = vec![
        ancestor(30, "codex", 1, false),
        ancestor(20, "bash", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    assert!(hook::emit::pick_root(chain.into_iter(), Harness::Claude, &[]).is_none());
}

#[test]
fn should_fall_back_to_cwd_when_a_codex_app_server_is_an_ancestor() {
    let chain = vec![
        ancestor(30, "bash", 0, false),
        ancestor(20, "codex", 0, true),
        ancestor(10, "codex", 1, false),
    ];
    assert!(hook::emit::pick_root(chain.into_iter(), Harness::Codex, &[]).is_none());
}

#[test]
fn should_still_find_a_root_through_sh_and_bash_wrappers() {
    let chain = vec![
        ancestor(40, "sh", 1, false),
        ancestor(30, "bash", 1, false),
        ancestor(20, "sh", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    let key = hook::emit::pick_root(chain.into_iter(), Harness::Claude, &[]).unwrap();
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
    let key = hook::emit::pick_root(chain.into_iter(), Harness::Claude, &[]).unwrap();
    assert_eq!(key.pid, 30);
}

fn pbtool(comm: &str) -> Vec<switchboard::harness::Custom> {
    let (customs, skipped) = switchboard::harness::parse_customs(&format!("pbtool {comm}\n"));
    assert!(skipped.is_empty());
    customs
}

fn custom_harness(customs: &[switchboard::harness::Custom]) -> Harness {
    Harness::configured("pbtool", customs).unwrap()
}

#[test]
fn should_pick_a_custom_root_when_the_first_harness_ancestor_has_the_configured_comm() {
    let customs = pbtool("pbcomm");
    let chain = vec![
        ancestor(40, "switchboard-hook", 0, false),
        ancestor(30, "pbcomm", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    let key = hook::emit::pick_root(chain.into_iter(), custom_harness(&customs), &customs).unwrap();
    assert_eq!(key.pid, 30);
}

#[test]
fn should_return_no_root_when_the_first_harness_ancestor_is_a_different_harness() {
    let customs = pbtool("pbcomm");
    let chain = vec![
        ancestor(30, "pbcomm", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    assert!(hook::emit::pick_root(chain.into_iter(), Harness::Claude, &customs).is_none());
    let chain = vec![
        ancestor(30, "claude", 1, false),
        ancestor(10, "pbcomm", 1, false),
    ];
    assert!(hook::emit::pick_root(chain.into_iter(), custom_harness(&customs), &customs).is_none());
}

#[test]
fn should_skip_non_harness_ancestors_before_a_custom_root() {
    let customs = pbtool("pbcomm");
    let chain = vec![
        ancestor(40, "sh", 1, false),
        ancestor(30, "sh", 1, false),
        ancestor(10, "pbcomm", 1, false),
    ];
    let key = hook::emit::pick_root(chain.into_iter(), custom_harness(&customs), &customs).unwrap();
    assert_eq!(key.pid, 10);
}

#[test]
fn should_not_match_a_custom_comm_when_the_customs_are_empty() {
    let customs = pbtool("pbcomm");
    let chain = vec![ancestor(10, "pbcomm", 1, false)];
    assert!(hook::emit::pick_root(chain.into_iter(), custom_harness(&customs), &[]).is_none());
}

#[cfg(unix)]
struct Rig {
    root: std::path::PathBuf,
    socket: std::os::unix::net::UnixDatagram,
}

#[cfg(unix)]
impl Rig {
    fn new(name: &str, harnesses: &str) -> Rig {
        let root = temp(name);
        std::fs::create_dir_all(root.join("run")).unwrap();
        std::fs::write(root.join("harnesses"), harnesses).unwrap();
        let socket = std::os::unix::net::UnixDatagram::bind(root.join("run/hooks.sock")).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_millis(400)))
            .unwrap();
        Rig { root, socket }
    }

    fn env(&self) -> Vec<(&'static str, std::path::PathBuf)> {
        vec![
            ("SWITCHBOARD_RUNTIME_DIR", self.root.join("run")),
            ("XDG_RUNTIME_DIR", self.root.join("run")),
            ("SWITCHBOARD_HARNESSES", self.root.join("harnesses")),
            ("HOME", self.root.clone()),
            ("XDG_CONFIG_HOME", self.root.clone()),
        ]
    }

    fn run(&self, name: &str, payload: &str) -> std::process::Output {
        self.run_with(name, payload, &[])
    }

    fn run_with(&self, name: &str, payload: &str, extra: &[(&str, &str)]) -> std::process::Output {
        use std::io::Write;
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard-hook"))
            .args([name, "RunStart"])
            .env_clear()
            .envs(self.env())
            .envs(extra.iter().copied())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(payload.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn receive(&self) -> Option<switchboard::model::events::Hook> {
        let mut bytes = vec![0; 70000];
        let n = self.socket.recv(&mut bytes).ok()?;
        match switchboard::wire::decode(&bytes[..n]).unwrap().kind {
            EventKind::Hook(hook) => Some(hook),
            other => panic!("{other:?}"),
        }
    }
}

#[cfg(unix)]
impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(unix)]
const PAYLOAD: &str = r#"{"session_id":"abc","cwd":"/nonexistent-switchboard-cwd"}"#;

#[cfg(unix)]
#[test]
fn should_exit_silently_without_sending_when_the_name_is_unconfigured_miscased_or_malformed() {
    let rig = Rig::new("hook-silent", "pbtool pbcomm\n");
    for name in [
        "goose",
        "Pbtool",
        "PBTOOL",
        "pbtool:x",
        "",
        "pb tool",
        "../pbtool",
    ] {
        let output = rig.run(name, PAYLOAD);
        assert!(output.status.success(), "{name:?}");
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{name:?}"
        );
        assert!(rig.receive().is_none(), "{name:?}");
    }
}

#[cfg(unix)]
#[test]
fn should_send_a_prefixed_session_without_a_key_when_no_custom_ancestor_or_cwd_match_exists() {
    let rig = Rig::new("hook-nokey", "pbtool pbcomm\n");
    assert!(rig.run("pbtool", PAYLOAD).status.success());
    let hook = rig.receive().unwrap();
    assert_eq!(hook.session, "pbtool:abc");
    assert!(hook.key.is_none());
}

#[cfg(unix)]
#[test]
fn should_keep_the_session_unprefixed_when_the_name_is_built_in() {
    let rig = Rig::new("hook-builtin", "pbtool pbcomm\n");
    assert!(rig.run("claude", PAYLOAD).status.success());
    assert_eq!(rig.receive().unwrap().session, "abc");
}

#[cfg(unix)]
#[test]
fn should_route_a_claude_session_as_metered_when_the_hook_sees_a_backend_flag() {
    let rig = Rig::new("hook-backend", "");
    let route = |extra: &[(&str, &str)]| {
        assert!(rig.run_with("claude", PAYLOAD, extra).status.success());
        let hook = rig.receive().unwrap();
        let session = switchboard::pricing::Session {
            harness: Some(Harness::Claude),
            cwd: None,
            provider: hook.provider.as_deref(),
        };
        let report = switchboard::model::events::Usage {
            at: 1,
            key: ProcessKey {
                pid: 1,
                starttime: 1,
                boot: 1,
            }
            .into(),
            session: hook.session.clone(),
            message: "m".into(),
            child: None,
            model: "claude-opus-5-5".into(),
            provider: None,
            tokens: [1, 0, 0, 0],
            cost_micros: None,
        };
        switchboard::pricing::route(&[], &session, &report)
    };
    use switchboard::pricing::Route;
    assert_eq!(route(&[("CLAUDE_CODE_USE_BEDROCK", "1")]), Route::Metered);
    assert_eq!(route(&[("CLAUDE_CODE_USE_VERTEX", "1")]), Route::Metered);
    assert_eq!(route(&[]), Route::Plan);
    assert_eq!(route(&[("CLAUDE_CODE_USE_BEDROCK", "0")]), Route::Plan);
    assert_eq!(route(&[("CLAUDE_CODE_USE_FOUNDRY", "1")]), Route::Metered);
    assert_eq!(route(&[("CLAUDE_CODE_USE_FOUNDRY", "0")]), Route::Plan);
    assert_eq!(route(&[("CLAUDE_CODE_USE_OTHER", "1")]), Route::Plan);
}

#[cfg(unix)]
#[test]
fn should_send_an_unprefixed_session_when_the_name_is_opencode_and_no_harness_is_listed() {
    let rig = Rig::new("hook-opencode", "");
    assert!(rig.run("opencode", PAYLOAD).status.success());
    assert_eq!(rig.receive().unwrap().session, "abc");
}

#[test]
fn should_pick_the_opencode_tui_when_its_plugin_spawned_the_hook() {
    let chain = vec![
        ancestor(40, "switchboard-hook", 0, false),
        ancestor(30, "opencode", 1, false),
        ancestor(20, "bash", 1, false),
        ancestor(10, "claude", 1, false),
    ];
    let key = hook::emit::pick_root(chain.into_iter(), Harness::Opencode, &[]).unwrap();
    assert_eq!(key.pid, 30);
}

#[cfg(unix)]
#[test]
fn should_drop_the_event_when_the_prefixed_session_id_exceeds_256_bytes() {
    let rig = Rig::new("hook-long", "pbtool pbcomm\n");
    let fits = format!(r#"{{"session_id":"{}"}}"#, "a".repeat(249));
    let over = format!(r#"{{"session_id":"{}"}}"#, "a".repeat(250));
    assert!(rig.run("pbtool", &fits).status.success());
    assert_eq!(rig.receive().unwrap().session.len(), 256);
    assert!(rig.run("pbtool", &over).status.success());
    assert!(rig.receive().is_none());
}

#[cfg(unix)]
#[test]
fn should_send_nothing_when_the_payload_is_hostile_for_a_custom_name() {
    let rig = Rig::new("hook-hostile", "pbtool pbcomm\n");
    for payload in [
        "",
        "[]",
        "null",
        "{\"session_id\":5}",
        "{\"session_id\":\"\"}",
        "{",
        "\"x\"",
    ] {
        let output = rig.run("pbtool", payload);
        assert!(output.status.success(), "{payload:?}");
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{payload:?}"
        );
        assert!(rig.receive().is_none(), "{payload:?}");
    }
}

#[cfg(unix)]
// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_send_a_hook_with_the_custom_root_key_when_run_under_the_custom_comm_on_a_pty() {
    let tool = Tool::sh();
    let rig = Rig::new("hook-pty", &format!("pbtool {}\n", tool.comm));
    let payload = rig.root.join("payload.json");
    std::fs::write(&payload, PAYLOAD).unwrap();
    let script = format!(
        "'{}' pbtool RunStart < '{}'; read x",
        env!("CARGO_BIN_EXE_switchboard-hook"),
        payload.display()
    );
    let pty = Pty::spawn(&tool, &["-c", &script], &rig.env());
    let hook = rig.receive().expect("hook datagram");
    let key = switchboard::process::key_for_pid(pty.pid).unwrap();
    assert_eq!(hook.session, "pbtool:abc");
    assert_eq!(hook.key, Some(key.into()));
}

#[test]
fn should_clear_the_child_call_when_auto_mode_denies_it() {
    let h = parsed(
        json!({"session_id":"s", "agent_id":"child", "tool_name":"Bash", "tool_use_id":"call",
            "tool_input":{"command":"PRIVATE"}, "reason":"PRIVATE REASON"}),
        "ApprovalDenied",
    )
    .unwrap();
    assert_eq!(h.action, Action::AttentionClear);
    assert_eq!(h.writer, "child");
    assert_eq!(h.correlation.as_deref(), Some("call"));
    assert_eq!(h.tool.as_deref(), Some("Bash"));
}

#[test]
fn should_clear_nothing_when_a_denial_has_no_call_id() {
    let mut spans = switchboard::model::spans::Spans::default();
    let raise = parsed(
        json!({"session_id":"s", "agent_id":"child", "tool_name":"Bash", "tool_use_id":"call"}),
        "AttentionRaise",
    )
    .unwrap();
    spans.apply(&raise, 10);
    let denied = parsed(
        json!({"session_id":"s", "agent_id":"child", "tool_name":"Bash"}),
        "ApprovalDenied",
    )
    .unwrap();
    spans.apply(&denied, 20);
    assert_eq!(spans.status(), Status::Permission);
}

fn stop_events(payload: serde_json::Value) -> Vec<switchboard::model::events::Event> {
    let events = parse_all(
        &payload,
        "Stop",
        Some(ProcessKey {
            pid: 42,
            starttime: 7,
            boot: 1,
        }),
        10,
    );
    for event in &events {
        let decoded =
            switchboard::wire::decode(&switchboard::wire::encode(event).unwrap()).unwrap();
        assert_eq!(format!("{event:?}"), format!("{decoded:?}"));
    }
    events
}

fn listed(tasks: serde_json::Value) -> Option<Vec<switchboard::model::events::TaskDeclared>> {
    let mut payload = json!({"session_id":"s"});
    if !tasks.is_null() {
        payload["background_tasks"] = tasks;
    }
    stop_events(payload)
        .into_iter()
        .find_map(|event| match event.kind {
            EventKind::TaskSnapshot { tasks, .. } => Some(tasks),
            _ => None,
        })
}

fn shell() -> serde_json::Value {
    json!([{"id":"bgrbeekgn", "type":"shell", "status":"running", "description":"cargo test", "command":"PRIVATE COMMAND"}])
}

fn stopped_with(tasks: serde_json::Value, wakes: bool) -> switchboard::model::spans::Spans {
    use switchboard::model::spans::Spans;
    let mut spans = Spans::new(wakes);
    let start = parsed(json!({"session_id":"s"}), "RunStart").unwrap();
    spans.apply(&start, 1000);
    for event in stop_events(json!({"session_id":"s", "background_tasks": tasks})) {
        match event.kind {
            EventKind::Hook(h) => {
                spans.apply(&h, 2000);
            }
            EventKind::TaskSnapshot { tasks, .. } => spans.tasks.snapshot(&tasks, 2000),
            _ => {}
        }
    }
    spans
}

#[test]
fn should_list_a_running_shell_in_the_snapshot_when_stop_lists_it() {
    let tasks = listed(shell()).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].kind, switchboard::model::tasks::TaskKind::Process);
}

#[test]
fn should_not_send_the_shell_command_when_stop_lists_a_running_shell() {
    let payload = json!({"session_id":"s", "background_tasks": shell()});
    let record = parse(&payload, "RunEnd", None, 10).unwrap();
    let bytes = switchboard::wire::encode(&record).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE"));
}

#[test]
fn should_send_an_empty_snapshot_when_stop_has_empty_background_tasks_and_none_when_absent() {
    assert_eq!(listed(json!([])), Some(Vec::new()));
    assert_eq!(listed(serde_json::Value::Null), None);
}

#[test]
fn should_treat_background_tasks_as_absent_when_it_is_malformed() {
    for tasks in [
        json!("shell"),
        json!(3),
        json!(true),
        json!({"id":"b1", "type":"shell"}),
    ] {
        assert_eq!(listed(tasks.clone()), None, "{tasks}");
    }
    assert_eq!(listed(json!(["b1", 2, null, []])), Some(Vec::new()));
}

#[test]
fn should_show_waiting_until_the_wake_up_turn_when_stop_lists_a_running_shell() {
    let mut spans = stopped_with(shell(), true);
    assert_eq!(spans.status(), Status::Waiting);
    let start = parsed(json!({"session_id":"s"}), "RunStart").unwrap();
    spans.apply(&start, 3000);
    assert_eq!(spans.status(), Status::Working);
    spans.apply(&parsed(json!({"session_id":"s"}), "RunEnd").unwrap(), 4000);
    spans.tasks.snapshot(&[], 4000);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_list_a_task_when_it_is_pending_or_has_no_status() {
    assert_eq!(
        listed(json!([{"id":"b1", "type":"shell", "status":"pending"}]))
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        listed(json!([{"id":"b1", "type":"shell"}])).unwrap().len(),
        1
    );
}

#[test]
fn should_not_list_a_task_when_it_has_finished_or_an_unknown_status() {
    for status in [
        json!("completed"),
        json!("failed"),
        json!("killed"),
        json!("Running"),
        json!(""),
        json!(1),
        json!(null),
    ] {
        let tasks = json!([{"id":"b1", "type":"shell", "status": status}]);
        assert_eq!(listed(tasks.clone()), Some(Vec::new()), "{tasks}");
    }
}

fn running(kind: &str) -> serde_json::Value {
    json!({"id":"b", "type":kind, "status":"running"})
}

fn running_shell(command: &str) -> serde_json::Value {
    json!({"id":"b", "type":"shell", "status":"running", "command":command})
}

#[test]
fn should_list_an_agent_task_without_counting_it_when_only_stop_lists_a_subagent() {
    for kind in ["subagent", "workflow", "cloud session"] {
        let spans = stopped_with(json!([running(kind)]), true);
        assert_eq!(spans.tasks.tasks().len(), 1, "{kind}");
        assert_eq!(spans.status(), Status::Idle, "{kind}");
    }
}

#[test]
fn should_show_waiting_when_stop_lists_a_monitor() {
    let shell =
        json!({"id":"b", "type":"monitor", "status":"running", "command":"gh run watch 42"});
    let mcp =
        json!({"id":"m", "type":"monitor", "status":"running", "server":"ci", "tool":"watch_run"});
    for monitor in [shell, mcp] {
        let spans = stopped_with(json!([monitor]), true);
        assert_eq!(spans.status(), Status::Waiting, "{monitor}");
    }
}

#[test]
fn should_show_idle_when_stop_lists_only_a_websocket_watch() {
    let watch = json!({"id":"si3a4vf5s", "type":"monitor", "status":"running", "description":"artifact comments"});
    let spans = stopped_with(json!([watch]), true);
    assert!(spans.tasks.tasks().is_empty());
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_show_idle_when_stop_lists_an_mcp_task() {
    let spans = stopped_with(json!([running("MCP task")]), true);
    assert_eq!(spans.tasks.tasks().len(), 1);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_show_idle_when_stop_lists_only_teammates() {
    let tasks = json!([{"id":"t1", "type":"teammate", "status":"running"}, {"id":"t2", "type":"teammate", "status":"running"}]);
    let spans = stopped_with(tasks, true);
    assert_eq!(spans.tasks.tasks().len(), 2);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_show_scheduled_when_the_only_shell_is_a_bare_sleep() {
    for command in ["sleep 1500", "sleep 30s", "  sleep 2m "] {
        let spans = stopped_with(json!([running_shell(command)]), true);
        assert_eq!(spans.status(), Status::Scheduled, "{command}");
        assert_eq!(
            spans.tasks.tasks()[0].kind,
            switchboard::model::tasks::TaskKind::Timer,
            "{command}"
        );
    }
}

#[test]
fn should_show_waiting_when_the_shell_command_is_not_a_bare_sleep() {
    for command in [
        "cargo test",
        "sleep 5 && cargo test",
        "sleep abc",
        "sed -i s/a/b/ f",
    ] {
        let spans = stopped_with(json!([running_shell(command)]), true);
        assert_eq!(spans.status(), Status::Waiting, "{command}");
    }
}

#[test]
fn should_show_waiting_when_the_shell_has_no_command_or_a_non_string_command() {
    for task in [
        running("shell"),
        json!({"id":"b", "type":"shell", "status":"running", "command":5}),
        json!({"id":"b", "type":"shell", "status":"running", "command":null}),
    ] {
        let spans = stopped_with(json!([task.clone()]), true);
        assert_eq!(spans.status(), Status::Waiting, "{task}");
    }
}

#[test]
fn should_show_idle_when_the_harness_does_not_wake_and_a_shell_runs() {
    let spans = stopped_with(shell(), false);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_show_idle_when_the_only_shell_is_a_server() {
    for command in ["npx astro dev --port 4391", "npm run dev", "vite"] {
        let spans = stopped_with(json!([running_shell(command)]), true);
        assert_eq!(spans.status(), Status::Idle, "{command}");
    }
}

#[test]
fn should_list_nothing_when_the_kind_is_ignored_unknown_or_missing() {
    for kind in [
        "dream",
        "auto-mode scan",
        "memory import",
        "frobnicator",
        "Shell",
        "",
    ] {
        assert_eq!(listed(json!([running(kind)])), Some(Vec::new()), "{kind}");
    }
    let missing = json!({"id":"b", "status":"running", "command":"cargo test"});
    assert_eq!(listed(json!([missing])), Some(Vec::new()));
}

#[test]
fn should_not_panic_when_task_entries_are_malformed() {
    let tasks = json!(["x", 3, null, [], {"type":5, "status":"running"}, {"type":["shell"], "status":"running"}, {"type":null}]);
    assert_eq!(listed(tasks), Some(Vec::new()));
    let tasks = json!(["x", {"id":"b", "type":"shell", "status":"running", "command":{"a":1}}]);
    assert_eq!(listed(tasks).unwrap().len(), 1);
}

#[test]
fn should_show_waiting_when_stop_has_the_2026_11_18_shape() {
    let tasks = json!([
        {"id":"t93lykl3n", "type":"teammate", "status":"running", "description":"a"},
        {"id":"t716mqgw9", "type":"teammate", "status":"running", "description":"b"},
        running_shell("sed -n '1,40p' notes.txt"),
        running_shell("sleep 1500"),
        running_shell("commodore run"),
        running_shell("python3 - <<'EOF'\nprint(1)\nEOF"),
    ]);
    assert_eq!(stopped_with(tasks, true).status(), Status::Waiting);
}

#[test]
fn should_not_send_a_sleep_or_teammate_command_when_stop_lists_them() {
    let payload = json!({"session_id":"s", "background_tasks": [running_shell("PRIVATE SLEEP"), {"type":"teammate", "status":"running", "command":"PRIVATE TEAM"}]});
    let record = parse(&payload, "RunEnd", None, 10).unwrap();
    let bytes = switchboard::wire::encode(&record).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE"));
}

#[test]
fn should_list_a_cron_as_a_timer_when_stop_carries_session_crons() {
    let payload = json!({"session_id":"s", "session_crons":[{"id":"c1", "schedule":"*/5 * * * *", "recurring":true, "prompt":"check the build"}]});
    let tasks = stop_events(payload)
        .into_iter()
        .find_map(|event| match event.kind {
            EventKind::TaskSnapshot { tasks, .. } => Some(tasks),
            _ => None,
        });
    let tasks = tasks.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].kind, switchboard::model::tasks::TaskKind::Timer);
    assert_eq!(tasks[0].command.as_deref(), Some("check the build"));
}

#[test]
fn should_show_scheduled_when_a_cron_is_scheduled_and_idle_when_the_list_is_empty() {
    use switchboard::model::spans::Spans;
    let mut spans = Spans::new(true);
    let start = parsed(json!({"session_id":"s"}), "RunStart").unwrap();
    spans.apply(&start, 1000);
    for (crons, expect) in [
        (
            json!([{"id":"c1", "schedule":"0 9 * * *", "recurring":false, "prompt":"wake"}]),
            Status::Scheduled,
        ),
        (json!([]), Status::Idle),
    ] {
        for event in stop_events(json!({"session_id":"s", "session_crons": crons})) {
            match event.kind {
                EventKind::Hook(h) => {
                    spans.apply(&h, 2000);
                }
                EventKind::TaskSnapshot { tasks, .. } => spans.tasks.snapshot(&tasks, 2000),
                _ => {}
            }
        }
        assert_eq!(spans.status(), expect);
    }
}

#[test]
fn should_not_send_a_cron_prompt_secret_when_it_looks_like_an_assignment() {
    let payload = json!({"session_id":"s", "session_crons":[{"id":"c1", "schedule":"0 9 * * *", "recurring":true, "prompt":"API_TOKEN=abc123 run"}]});
    let found = stop_events(payload)
        .into_iter()
        .any(|event| match event.kind {
            EventKind::TaskSnapshot { tasks, .. } => tasks
                .iter()
                .any(|t| t.command.as_deref().is_some_and(|c| c.contains("abc123"))),
            _ => false,
        });
    assert!(!found);
}

#[test]
fn should_parse_a_reported_child() {
    let key = ProcessKey {
        pid: 7,
        starttime: 1,
        boot: 1,
    };
    let payload = json!({"session_id":"s", "agent_id":"call/1#0", "label":"scout", "start":10, "last_activity":20, "blocking":true});
    let record = parse(&payload, "ChildObserved", Some(key), 30).unwrap();
    let EventKind::ChildObserved(c) =
        switchboard::wire::decode(&switchboard::wire::encode(&record).unwrap())
            .unwrap()
            .kind
    else {
        panic!()
    };
    assert_eq!(
        (
            c.id.as_str(),
            c.label.as_str(),
            c.start,
            c.last_activity,
            c.end,
            c.blocking
        ),
        ("call/1#0", "scout", 10, 20, None, true)
    );
    assert!(parse(&payload, "ChildObserved", None, 30).is_none());
}

#[test]
fn should_read_model_and_agent_type_when_session_start_carries_them() {
    let payload = json!({"session_id":"s", "model":"claude-opus-5-5", "agent_type":"Explore"});
    let EventKind::Hook(h) = parse(&payload, "SessionStart", None, 10).unwrap().kind else {
        panic!()
    };
    assert_eq!(h.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(h.agent_type.as_deref(), Some("Explore"));
    assert_eq!(h.provider, None);
}

#[test]
fn should_leave_identity_none_when_the_payload_has_none_or_odd_values() {
    for payload in [
        json!({"session_id":"s"}),
        json!({"session_id":"s", "model":"", "agent_type":7, "provider":null}),
    ] {
        let EventKind::Hook(h) = parse(&payload, "SessionStart", None, 10).unwrap().kind else {
            panic!()
        };
        assert_eq!((h.model, h.provider, h.agent_type), (None, None, None));
    }
}

#[test]
fn should_cap_and_clean_identity_text_when_the_payload_is_long_or_has_control_characters() {
    let payload = json!({"session_id":"s", "model":"m".repeat(500), "agent_type":"Ex\nplore"});
    let EventKind::Hook(h) = parse(&payload, "SessionStart", None, 10).unwrap().kind else {
        panic!()
    };
    assert_eq!(h.model.unwrap().len(), 128);
    assert_eq!(h.agent_type.as_deref(), Some("Explore"));
}

#[test]
fn should_report_bedrock_when_claude_code_use_bedrock_is_set() {
    let env = |set: &'static [(&'static str, &'static str)]| {
        move |name: &str| {
            set.iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string())
        }
    };
    assert_eq!(
        switchboard::claude::claude_provider(env(&[("CLAUDE_CODE_USE_BEDROCK", "1")])),
        "bedrock"
    );
    assert_eq!(
        switchboard::claude::claude_provider(env(&[("CLAUDE_CODE_USE_VERTEX", "1")])),
        "vertex"
    );
    assert_eq!(
        switchboard::claude::claude_provider(env(&[("CLAUDE_CODE_USE_FOUNDRY", "1")])),
        "foundry"
    );
    assert_eq!(switchboard::claude::claude_provider(env(&[])), "anthropic");
    assert_eq!(
        switchboard::claude::claude_provider(env(&[("CLAUDE_CODE_USE_BEDROCK", "0")])),
        "anthropic"
    );
    assert_eq!(
        switchboard::claude::claude_provider(env(&[("CLAUDE_CODE_USE_BEDROCK", "")])),
        "anthropic"
    );
}

#[test]
fn should_ask_only_for_the_backend_flags_when_reading_the_provider() {
    let asked = std::cell::RefCell::new(Vec::new());
    switchboard::claude::claude_provider(|name| {
        asked.borrow_mut().push(name.to_owned());
        None
    });
    assert_eq!(
        asked.into_inner(),
        [
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY"
        ]
    );
}

#[test]
fn should_raise_user_input_only_when_the_tool_is_that_harness_own_question_tool() {
    let user_input = |harness, tool: &str| {
        let payload = json!({"session_id":"s", "tool_name":tool, "tool_use_id":"call"});
        match &switchboard::adapter::hook_events(harness, &payload, "ToolStart", None, 10)[0].kind {
            EventKind::Hook(h) => (h.action.clone(), h.user_input),
            _ => panic!(),
        }
    };
    assert_eq!(
        user_input(Harness::Claude, "ExitPlanMode"),
        (Action::AttentionRaise, true)
    );
    assert_eq!(
        user_input(Harness::Codex, "request_user_input"),
        (Action::AttentionRaise, true)
    );
    assert_eq!(
        user_input(Harness::Pi, "ExitPlanMode"),
        (Action::ToolStart, false)
    );
    assert_eq!(
        user_input(Harness::Codex, "AskUserQuestion"),
        (Action::ToolStart, false)
    );
}

#[test]
fn should_raise_user_input_when_a_payload_names_it_in_the_neutral_field() {
    let payload =
        json!({"session_id":"s", "tool_name":"ask", "tool_use_id":"call", "user_input":true});
    let EventKind::Hook(h) = parse(&payload, "ToolStart", None, 10).unwrap().kind else {
        panic!()
    };
    assert_eq!((h.action, h.user_input), (Action::AttentionRaise, true));
}
