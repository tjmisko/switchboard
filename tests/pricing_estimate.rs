mod common;

use serde_json::json;
use switchboard::{
    model::events::Usage,
    pricing::{Catalog, Source, estimate, load_cached},
    process::ProcessKey,
};

fn usage(model: &str, tokens: [u64; 4], cost_micros: Option<u64>) -> Usage {
    Usage {
        at: 1,
        key: ProcessKey {
            pid: 1,
            starttime: 1,
            boot: 1,
        }
        .into(),
        session: "s".into(),
        message: "m".into(),
        child: None,
        model: model.into(),
        tokens,
        cost_micros,
        provider: None,
    }
}

fn model(id: &str, prompt: &str) -> serde_json::Value {
    json!({"id": id, "pricing": {"prompt": prompt, "completion": "0"}})
}

fn catalog(models: serde_json::Value) -> Catalog {
    Catalog::parse(&json!({"data": models}), 5).unwrap()
}

#[test]
fn should_prefer_a_reported_cost_over_the_catalog() {
    let prices = catalog(json!([model("anthropic/claude-opus-5.5", "0.000004")]));
    let report = usage("claude-opus-5-5", [1_000_000, 0, 0, 0], Some(123));
    let cost = estimate(Some(&prices), &report, None);
    assert_eq!((cost.micros, cost.source), (Some(123), Source::Reported));
}

#[test]
fn should_price_from_the_catalog_when_no_cost_was_reported() {
    let prices = catalog(json!([model("anthropic/claude-opus-5.5", "0.000004")]));
    let report = usage("claude-opus-5-5", [1_000_000, 0, 0, 0], None);
    let cost = estimate(Some(&prices), &report, None);
    assert_eq!(
        (cost.micros, cost.source),
        (Some(4_000_000), Source::Catalog)
    );
}

#[test]
fn should_price_by_provider_and_model_when_the_same_model_has_two_providers() {
    let prices = catalog(json!([
        model("openai/gpt-x", "0.000001"),
        model("azure/gpt-x", "0.000002")
    ]));
    let report = usage("gpt-x", [1_000_000, 0, 0, 0], None);
    let price = |provider| estimate(Some(&prices), &report, provider).micros;
    assert_eq!(price(Some("azure")), Some(2_000_000));
    assert_eq!(price(Some("openai")), Some(1_000_000));
    assert_eq!(price(None), Some(1_000_000));
}

#[test]
fn should_price_by_model_alone_when_the_provider_is_not_in_the_catalog() {
    let prices = catalog(json!([model("openai/gpt-x", "0.000001")]));
    let report = usage("gpt-x", [1_000_000, 0, 0, 0], None);
    assert_eq!(
        estimate(Some(&prices), &report, Some("codex")).micros,
        Some(1_000_000)
    );
}

#[test]
fn should_report_unknown_when_the_catalog_has_no_entry() {
    let prices = catalog(json!([model("openai/gpt-x", "0.000001")]));
    let report = usage("mystery", [1, 0, 0, 0], None);
    let cost = estimate(Some(&prices), &report, None);
    assert_eq!((cost.micros, cost.source), (None, Source::Unknown));
}

#[test]
fn should_report_unknown_when_there_is_no_catalog() {
    let report = usage("claude-opus-5-5", [1, 0, 0, 0], None);
    let cost = estimate(None, &report, None);
    assert_eq!((cost.micros, cost.source), (None, Source::Unknown));
}

#[test]
fn should_load_the_cached_catalog_without_the_dashboard_feature() {
    let dir = common::scratch_dir(format!("switchboard-pricing-cache-{}", std::process::id()));
    let path = dir.join("openrouter-models.json");
    let body = json!({"data": [model("anthropic/claude-opus-5.5", "0.000004")]});
    std::fs::write(&path, body.to_string()).unwrap();
    let prices = load_cached(&path).unwrap();
    assert_eq!(
        prices.cost_micros("claude-opus-5-5", [1_000_000, 0, 0, 0]),
        Some(4_000_000)
    );
    assert!(prices.fetched_at > 0);
}

#[test]
fn should_load_no_catalog_when_the_cache_is_missing_or_unreadable() {
    let dir = common::scratch_dir(format!("switchboard-pricing-bad-{}", std::process::id()));
    assert!(load_cached(&dir.join("absent.json")).is_none());
    let garbled = dir.join("garbled.json");
    std::fs::write(&garbled, "not json").unwrap();
    assert!(load_cached(&garbled).is_none());
}

#[test]
fn should_price_by_the_usage_record_s_provider_when_it_carries_one() {
    let prices = catalog(json!([
        model("openai/gpt-x", "0.000001"),
        model("azure/gpt-x", "0.000002")
    ]));
    let report = Usage {
        provider: Some("azure".into()),
        ..usage("gpt-x", [1_000_000, 0, 0, 0], None)
    };
    assert_eq!(
        estimate(Some(&prices), &report, Some("openai")).micros,
        Some(2_000_000)
    );
    assert_eq!(
        estimate(Some(&prices), &report, None).micros,
        Some(2_000_000)
    );
}

#[test]
fn should_fall_back_to_model_only_pricing_when_the_provider_is_not_a_catalog_vendor() {
    let prices = catalog(json!([
        model("openai/gpt-x", "0.000001"),
        model("azure/gpt-x", "0.000002")
    ]));
    let report = Usage {
        provider: Some("bedrock".into()),
        ..usage("gpt-x", [1_000_000, 0, 0, 0], None)
    };
    assert_eq!(
        estimate(Some(&prices), &report, None).micros,
        Some(1_000_000)
    );
}
