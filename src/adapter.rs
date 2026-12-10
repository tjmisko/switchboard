use crate::{claude, harness::Harness, model::events::Event, process::ProcessKey};
use serde_json::Value;
use std::borrow::Cow;

pub fn prepare_hook(harness: Harness, payload: &mut Value) {
    if harness == Harness::Claude && payload.get("provider").is_none() {
        payload["provider"] = claude::claude_provider(|name| std::env::var(name).ok()).into();
    }
}

pub fn metered_backend(harness: Harness, provider: Option<&str>, model: &str) -> bool {
    match harness {
        Harness::Claude => claude::metered_backend(provider, model),
        Harness::Codex | Harness::Pi | Harness::Opencode | Harness::External(_) => false,
    }
}

pub fn hook_events(
    harness: Harness,
    payload: &Value,
    event: &str,
    key: Option<ProcessKey>,
    at: i64,
) -> Vec<Event> {
    let payload = user_input(harness, payload);
    let payload = payload.as_ref();
    match harness {
        Harness::Claude => claude::tasks::parse_all(payload, event, key, at),
        Harness::Codex | Harness::Pi | Harness::Opencode | Harness::External(_) => {
            crate::hook::parse(payload, event, key, at)
                .into_iter()
                .collect()
        }
    }
}

fn user_input(harness: Harness, payload: &Value) -> Cow<'_, Value> {
    let tool = payload.get("tool_name").and_then(Value::as_str);
    if !tool.is_some_and(|tool| harness.rules().user_input_tools.contains(&tool)) {
        return Cow::Borrowed(payload);
    }
    let mut payload = payload.clone();
    payload["user_input"] = true.into();
    Cow::Owned(payload)
}
