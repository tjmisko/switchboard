//! Claude Code observers supplementing hooks.

pub mod backfill;
pub mod idle;
pub mod paths;
#[cfg(feature = "history")]
pub mod rebuild;
pub mod scan;
pub mod tasks;
pub mod transcript;
pub mod workflows;

use crate::limit::hit_limit;

// The only variables the hook reads to tell how Claude Code is billed.
pub const BACKEND_FLAGS: [(&str, &str); 3] = [
    ("CLAUDE_CODE_USE_BEDROCK", "bedrock"),
    ("CLAUDE_CODE_USE_VERTEX", "vertex"),
    ("CLAUDE_CODE_USE_FOUNDRY", "foundry"),
];

// Native hook names, as hooks from older installs still pass them.
pub const HOOK_ALIASES: [(&str, &str); 10] = [
    ("UserPromptSubmit", "RunStart"),
    ("Stop", "RunEnd"),
    ("StopFailure", "RunFailed"),
    ("PermissionRequest", "AttentionRaise"),
    ("PermissionDenied", "ApprovalDenied"),
    ("PreToolUse", "ToolStart"),
    ("PostToolUse", "ToolEnd"),
    ("PostToolUseFailure", "ToolFailed"),
    ("SubagentStart", "ChildSpawn"),
    ("SubagentStop", "ChildStop"),
];

pub fn claude_provider(var: impl Fn(&str) -> Option<String>) -> &'static str {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty() && v != "0");
    BACKEND_FLAGS
        .into_iter()
        .find(|(flag, _)| set(flag))
        .map_or("anthropic", |(_, provider)| provider)
}

pub fn metered_backend(provider: Option<&str>, model: &str) -> bool {
    if BACKEND_FLAGS
        .iter()
        .any(|(_, backend)| provider == Some(*backend))
    {
        return true;
    }
    let model = model.to_ascii_lowercase();
    let bedrock = model.contains("anthropic.claude-");
    let vertex = model.starts_with("claude-") && model.contains('@');
    bedrock || vertex
}

pub fn limit(error: &str, message: &str) -> bool {
    let lower = message.to_lowercase();
    match error {
        "rate_limit" => hit_limit(&lower) || lower.contains("out of usage"),
        "billing_error" => true,
        _ => false,
    }
}

pub fn summary_turn(value: &serde_json::Value) -> Option<(&'static str, String)> {
    if value["isSidechain"] == true || value["isMeta"] == true {
        return None;
    }
    let role = match value["type"].as_str()? {
        "user" => "User",
        "assistant" => "Assistant",
        _ => return None,
    };
    Some((
        role,
        crate::summary::text_parts(&value["message"]["content"], &["text"]),
    ))
}
