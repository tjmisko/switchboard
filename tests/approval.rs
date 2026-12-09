use serde_json::json;
use switchboard::model::status::Status;
use switchboard::{model::events::EventKind, model::spans::Spans};

fn feed(spans: &mut Spans, writer: &str, event: &str, call: Option<&str>, tool: &str, at: i64) {
    let payload = json!({"session_id":"session", "agent_id":writer,
        "tool_name":tool, "tool_use_id":call});
    for event in
        switchboard::adapter::hook_events(switchboard::Harness::Claude, &payload, event, None, at)
    {
        if let EventKind::Hook(hook) = event.kind {
            spans.apply(&hook, at);
        }
    }
}

#[test]
fn completed_children_do_not_exhaust_permission_matching() {
    for outcome in ["PostToolUse", "PostToolUseFailure", "PermissionResolved"] {
        for tool in ["Bash", "AskUserQuestion"] {
            let mut spans = Spans::default();
            feed(&mut spans, "", "RunStart", None, "", 1);
            for n in 0..300 {
                let writer = format!("child-{n}");
                let at = 10 + n * if tool == "Bash" { 3 } else { 300_000 };
                feed(
                    &mut spans,
                    &writer,
                    "PreToolUse",
                    Some("old-call"),
                    tool,
                    at,
                );
                feed(
                    &mut spans,
                    &writer,
                    "PostToolUse",
                    Some("old-call"),
                    tool,
                    at + 1,
                );
                if tool != "Bash" {
                    spans.expire(at + 120_001);
                }
            }
            feed(
                &mut spans,
                "current",
                "PreToolUse",
                Some("call"),
                tool,
                90_000_000,
            );
            feed(
                &mut spans,
                "current",
                "PermissionRequest",
                None,
                tool,
                90_000_001,
            );
            assert_eq!(spans.status(), Status::Permission);
            feed(
                &mut spans,
                "current",
                outcome,
                Some("call"),
                tool,
                90_000_100,
            );
            assert_eq!(spans.status(), Status::Working, "{tool}: {outcome}");
            assert_eq!(spans.closed_attention.last().unwrap().2, 90_000_100);
        }
    }
}

#[test]
fn abandoned_children_release_capacity_without_forgetting_recent_calls() {
    let mut spans = Spans::default();
    for n in 0..255 {
        feed(
            &mut spans,
            &format!("old-{n}"),
            "PreToolUse",
            Some("old-call"),
            "Bash",
            1,
        );
    }
    feed(
        &mut spans,
        "recent",
        "PreToolUse",
        Some("recent-call"),
        "Bash",
        1_700_000,
    );
    spans.expire(1_800_001);
    feed(
        &mut spans,
        "current",
        "PreToolUse",
        Some("call"),
        "Bash",
        1_800_002,
    );
    feed(
        &mut spans,
        "current",
        "PermissionRequest",
        None,
        "Bash",
        1_800_003,
    );
    feed(
        &mut spans,
        "recent",
        "PermissionRequest",
        None,
        "Bash",
        1_800_004,
    );
    feed(
        &mut spans,
        "current",
        "PostToolUse",
        Some("call"),
        "Bash",
        1_800_005,
    );
    assert_eq!(spans.status(), Status::Permission);
    feed(
        &mut spans,
        "recent",
        "PostToolUseFailure",
        Some("recent-call"),
        "Bash",
        1_800_006,
    );
    assert_ne!(spans.status(), Status::Permission);
    assert!(spans.attention.iter().all(|s| s.end.is_some()));
}
