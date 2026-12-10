use serde_json::json;
use switchboard::model::status::Status;
use switchboard::{
    claude, codex, hook, limit,
    model::events::{Action, EventKind, Hook},
    model::spans::Spans,
    wire,
};

fn top(action: Action) -> Hook {
    Hook {
        key: None,
        session: "s".into(),
        writer: String::new(),
        correlation: None,
        action,
        user_input: false,
        label: None,
        tool: None,
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

fn action(payload: serde_json::Value, event: &str) -> Action {
    match hook::parse(&payload, event, None, 10).unwrap().kind {
        EventKind::Hook(h) => h.action,
        _ => panic!(),
    }
}

fn claude_action(payload: serde_json::Value, event: &str) -> Action {
    match &switchboard::adapter::hook_events(
        switchboard::Harness::Claude,
        &payload,
        event,
        None,
        10,
    )[0]
    .kind
    {
        EventKind::Hook(h) => h.action.clone(),
        _ => panic!(),
    }
}

#[test]
fn should_classify_claude_limit_when_rate_limit_names_a_subscription_limit() {
    assert!(claude::limit(
        "rate_limit",
        "You've hit your session limit \u{b7} resets 4pm (America/Los_Angeles)"
    ));
    assert!(claude::limit("rate_limit", "You've hit your weekly limit"));
    assert!(claude::limit("rate_limit", "You're out of usage credits."));
    assert!(claude::limit("billing_error", ""));
}

#[test]
fn should_not_classify_claude_limit_when_failure_is_transient() {
    assert!(!claude::limit(
        "rate_limit",
        "Too many requests, retry shortly"
    ));
    assert!(!claude::limit("rate_limit", ""));
    assert!(!claude::limit(
        "server_error",
        "You've hit your session limit"
    ));
    assert!(!claude::limit(
        "unknown",
        "API Error: Connection lost mid-response"
    ));
}

#[test]
fn should_classify_pi_limit_when_message_names_a_usage_limit() {
    assert!(limit::message(
        "You have hit your ChatGPT usage limit (plus plan). Try again in ~47 min."
    ));
    assert!(limit::message("429 insufficient_quota"));
    assert!(limit::message("Monthly usage limit reached"));
    assert!(!limit::message("Connection error."));
    assert!(!limit::message(""));
}

#[test]
fn should_classify_codex_limit_when_error_info_is_the_usage_tag() {
    assert!(codex::limit(&json!("usageLimitExceeded")));
    assert!(codex::limit(&json!("usage_limit_exceeded")));
    assert!(codex::limit(&json!({"usageLimitExceeded": {"x": 1}})));
    assert!(!codex::limit(&json!("httpConnectionFailed")));
    assert!(!codex::limit(&json!({"a": 1, "b": 2})));
    assert!(!codex::limit(&json!(null)));
    assert!(!codex::limit(&json!(7)));
}

#[test]
fn should_emit_run_limited_when_stop_failure_is_a_usage_limit() {
    let limited = json!({"session_id":"s","error":"rate_limit","last_assistant_message":"You've hit your session limit"});
    assert_eq!(
        claude_action(limited.clone(), "StopFailure"),
        Action::RunLimited
    );
    let plain = json!({"session_id":"s","error":"server_error","last_assistant_message":"boom"});
    assert_eq!(claude_action(plain, "StopFailure"), Action::RunFailed);
    let pi = json!({"session_id":"s","error_message":"You have hit your ChatGPT usage limit"});
    assert_eq!(action(pi, "RunFailed"), Action::RunLimited);
    assert_eq!(
        action(json!({"session_id":"s"}), "RunFailed"),
        Action::RunFailed
    );
}

#[test]
fn should_not_forward_failure_text_when_encoding_a_limited_hook() {
    let payload = json!({"session_id":"s","error":"rate_limit","last_assistant_message":"PRIVATE hit your session limit"});
    let record = claude::tasks::parse_all(&payload, "RunFailed", None, 10).remove(0);
    let bytes = wire::encode(&record).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("PRIVATE"));
    let EventKind::Hook(h) = wire::decode(&bytes).unwrap().kind else {
        panic!()
    };
    assert_eq!(h.action, Action::RunLimited);
}

#[test]
fn should_report_limited_when_the_run_ends_on_a_usage_limit() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    assert_eq!(spans.status(), Status::Working);
    assert!(spans.apply(&top(Action::RunLimited), 20));
    assert_eq!(spans.status(), Status::Limited);
}

#[test]
fn should_report_idle_when_the_run_fails_without_a_limit() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    spans.apply(&top(Action::RunFailed), 20);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_leave_limited_when_the_next_run_starts() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    spans.apply(&top(Action::RunLimited), 20);
    spans.apply(&top(Action::RunStart), 30);
    assert_eq!(spans.status(), Status::Working);
    spans.apply(&top(Action::RunEnd), 40);
    assert_eq!(spans.status(), Status::Idle);
}

#[test]
fn should_stay_limited_when_a_duplicate_limit_arrives() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    spans.apply(&top(Action::RunLimited), 20);
    assert!(!spans.apply(&top(Action::RunLimited), 20));
    assert_eq!(spans.limits.len(), 1);
}

#[test]
fn should_not_reopen_limited_when_a_late_limit_follows_a_newer_run() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    spans.apply(&top(Action::RunLimited), 20);
    spans.apply(&top(Action::RunStart), 30);
    spans.apply(&top(Action::RunLimited), 15);
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_ignore_limit_when_a_subagent_hits_it() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    let child = Hook {
        writer: "child".into(),
        ..top(Action::RunLimited)
    };
    spans.apply(&child, 20);
    assert!(spans.limits.is_empty());
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_close_limited_when_the_session_closes() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    spans.apply(&top(Action::RunLimited), 20);
    spans.close(50);
    assert_ne!(spans.status(), Status::Limited);
}

#[test]
fn should_project_a_limited_segment_when_history_is_replayed() {
    let mut spans = Spans::default();
    spans.apply(&top(Action::RunStart), 10);
    spans.apply(&top(Action::RunLimited), 20);
    spans.apply(&top(Action::RunStart), 30);
    spans.project(0, Some(40), 0);
    let all: Vec<_> = spans
        .settled
        .iter()
        .chain(&spans.hot)
        .map(|s| (s.start, s.status as u8))
        .collect();
    assert_eq!(all, vec![(0, 0), (10, 1), (20, 6), (30, 1)]);
}

#[test]
fn should_read_a_non_claude_error_code_as_a_limit_when_it_names_one() {
    let failed =
        json!({"session_id":"s","error":"insufficient_quota","error_message":"quota exceeded"});
    assert_eq!(action(failed, "RunFailed"), Action::RunLimited);
    let other = json!({"session_id":"s","error":"server_error"});
    assert_eq!(action(other, "RunFailed"), Action::RunFailed);
}

#[test]
fn should_decide_a_claude_failure_by_its_error_code_when_the_text_names_a_quota() {
    let transient =
        json!({"session_id":"s","error":"server_error","error_message":"quota exceeded"});
    assert_eq!(claude_action(transient, "StopFailure"), Action::RunFailed);
}

#[test]
fn should_route_hooks_through_claude_extras_only_when_the_harness_is_claude() {
    let payload = json!({"session_id":"s","tool_use_id":"t","is_interrupt":true});
    let claude = switchboard::adapter::hook_events(
        switchboard::Harness::Claude,
        &payload,
        "PostToolUseFailure",
        None,
        10,
    );
    assert_eq!(claude.len(), 2);
    let pi = switchboard::adapter::hook_events(
        switchboard::Harness::Pi,
        &payload,
        "ToolFailed",
        None,
        10,
    );
    assert_eq!(pi.len(), 1);
}
