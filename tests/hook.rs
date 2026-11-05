use switchboard::{
    events::{Action, EventKind},
    hook,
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
