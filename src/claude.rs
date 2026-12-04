//! Claude Code observers supplementing hooks.

pub mod idle;
pub mod scan;
pub mod tasks;
pub mod workflows;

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
