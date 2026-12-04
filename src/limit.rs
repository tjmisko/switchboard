//! Recognizes usage-limit messages from each harness.

use serde_json::Value;

pub(crate) fn hit_limit(lower: &str) -> bool {
    let Some(at) = lower.find("hit your ") else {
        return false;
    };
    let rest = &lower[at + "hit your ".len()..];
    let words = rest
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == ' '))
        .next()
        .unwrap_or_default();
    words.split_whitespace().take(4).any(|w| w == "limit")
}

pub fn message(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("usage limit")
        || hit_limit(&lower)
        || lower.contains("out of usage")
        || [
            "gousagelimiterror",
            "freeusagelimiterror",
            "monthly usage limit reached",
            "available balance",
            "insufficient_quota",
            "out of budget",
            "quota exceeded",
            "no credits remaining",
        ]
        .iter()
        .any(|p| lower.contains(p))
}

pub fn payload(payload: &Value) -> bool {
    let text = |key: &str| payload.get(key).and_then(Value::as_str).unwrap_or_default();
    if let Some(error) = payload.get("error").and_then(Value::as_str) {
        return crate::claude::limit(error, text("last_assistant_message"));
    }
    message(text("error_message"))
}
