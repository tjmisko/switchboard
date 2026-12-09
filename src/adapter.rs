use crate::{claude, harness::Harness, model::events::Event, process::ProcessKey};
use serde_json::Value;

pub fn prepare_hook(harness: Harness, payload: &mut Value) {
    if harness == Harness::Claude && payload.get("provider").is_none() {
        payload["provider"] = claude::claude_provider(|name| std::env::var(name).ok()).into();
    }
}

pub fn hook_events(
    harness: Harness,
    payload: &Value,
    event: &str,
    key: Option<ProcessKey>,
    at: i64,
) -> Vec<Event> {
    match harness {
        Harness::Claude => claude::tasks::parse_all(payload, event, key, at),
        Harness::Codex | Harness::Pi | Harness::Opencode | Harness::External(_) => {
            crate::hook::parse(payload, event, key, at)
                .into_iter()
                .collect()
        }
    }
}
