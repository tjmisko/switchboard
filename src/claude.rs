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

pub fn claude_provider(var: impl Fn(&str) -> Option<String>) -> &'static str {
    let set = |name: &str| var(name).is_some_and(|v| !v.is_empty() && v != "0");
    if set("CLAUDE_CODE_USE_BEDROCK") {
        return "bedrock";
    }
    if set("CLAUDE_CODE_USE_VERTEX") {
        return "vertex";
    }
    if set("CLAUDE_CODE_USE_FOUNDRY") {
        return "foundry";
    }
    "anthropic"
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
