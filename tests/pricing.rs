use serde_json::{Value, json};
use switchboard::pricing::{Catalog, key};

fn catalog(models: Value) -> Option<Catalog> {
    Catalog::parse(&json!({ "data": models }), 1_000)
}

fn opus() -> Value {
    json!({"id": "anthropic/claude-opus-5.5", "pricing": {
        "prompt": "0.000004", "completion": "0.00002",
        "input_cache_read": "0.0000002", "input_cache_write": "0.000005"}})
}

fn sol() -> Value {
    json!({"id": "openai/gpt-6-sol", "pricing": {
        "prompt": "0.000002", "completion": "0.00001",
        "input_cache_read": "0.0000002", "input_cache_write": "0.0000025",
        "overrides": [{"min_prompt_tokens": 272000, "prompt": "0.000004", "completion": "0.000015",
            "input_cache_read": "0.0000004", "input_cache_write": "0.000005"}]}})
}

fn deepseek() -> Value {
    json!({"id": "deepseek/deepseek-v4.1-flash", "pricing": {
        "prompt": "0.0000003", "completion": "0.0000012", "input_cache_read": "0.000000006",
        "overrides": [{"utc_days": ["saturday", "sunday"], "prompt": "0.00000015", "completion": "0.0000006"}]}})
}

#[test]
fn should_meet_local_and_openrouter_names_on_one_key() {
    assert_eq!(key("claude-opus-5-5"), key("anthropic/claude-opus-5.5"));
    assert_eq!(
        key("claude-haiku-4-5-20251001"),
        key("anthropic/claude-haiku-4.5")
    );
    assert_eq!(key("gpt-5.6-sol"), key("openai/gpt-5.6-sol"));
    assert_ne!(key("claude-opus-5"), key("claude-opus-5-5"));
}

#[test]
fn should_price_every_bucket_when_a_claude_model_uses_dashes_locally() {
    let prices = catalog(json!([opus()])).unwrap();
    // 1M each: $4 input + $20 output + $0.20 read + $5 write
    let tokens = [1_000_000, 1_000_000, 1_000_000, 1_000_000];
    assert_eq!(
        prices.cost_micros("claude-opus-5-5", tokens),
        Some(29_200_000)
    );
    assert_eq!(
        prices.cost_micros("CLAUDE-OPUS-5-5", tokens),
        Some(29_200_000)
    );
}

#[test]
fn should_match_the_exact_id_when_the_local_model_carries_a_vendor_prefix() {
    let prices = catalog(json!([deepseek()])).unwrap();
    assert_eq!(
        prices.cost_micros("deepseek/deepseek-v4.1-flash", [1_000_000, 0, 0, 0]),
        Some(300_000)
    );
}

#[test]
fn should_use_the_long_context_rates_when_the_prompt_reaches_the_threshold() {
    let prices = catalog(json!([sol()])).unwrap();
    assert_eq!(
        prices.cost_micros("gpt-6-sol", [271_999, 0, 0, 0]),
        Some(543_998)
    );
    // The threshold counts cached and written input too.
    assert_eq!(
        prices.cost_micros("gpt-6-sol", [100_000, 0, 172_000, 0]),
        Some(400_000 + 68_800)
    );
}

#[test]
fn should_keep_the_base_rate_when_an_override_depends_on_the_time_of_day() {
    let prices = catalog(json!([deepseek()])).unwrap();
    assert_eq!(
        prices.cost_micros("deepseek/deepseek-v4.1-flash", [10_000_000, 0, 0, 0]),
        Some(3_000_000)
    );
}

#[test]
fn should_refuse_a_price_when_the_model_is_unknown() {
    let prices = catalog(json!([opus()])).unwrap();
    assert_eq!(prices.cost_micros("claude-opus-9", [1, 1, 0, 0]), None);
    assert_eq!(prices.cost_micros("", [1, 0, 0, 0]), None);
}

#[test]
fn should_refuse_a_price_when_a_used_bucket_has_no_rate() {
    let prices = catalog(json!([deepseek()])).unwrap();
    assert_eq!(
        prices.cost_micros("deepseek/deepseek-v4.1-flash", [1, 1, 1, 1]),
        None
    );
    assert!(
        prices
            .cost_micros("deepseek/deepseek-v4.1-flash", [1, 1, 1, 0])
            .is_some()
    );
}

#[test]
fn should_cost_nothing_when_no_tokens_were_used_even_for_an_unknown_model() {
    let prices = catalog(json!([opus()])).unwrap();
    assert_eq!(prices.cost_micros("<synthetic>", [0, 0, 0, 0]), Some(0));
}

#[test]
fn should_prefer_the_first_party_listing_when_two_vendors_share_a_name() {
    let reseller =
        json!({"id": "someone/claude-opus-5.5", "pricing": {"prompt": "0.1", "completion": "0.1"}});
    for order in [
        json!([reseller.clone(), opus()]),
        json!([opus(), reseller.clone()]),
    ] {
        let prices = catalog(order).unwrap();
        assert_eq!(
            prices.cost_micros("claude-opus-5-5", [1_000_000, 0, 0, 0]),
            Some(4_000_000)
        );
    }
}

#[test]
fn should_refuse_an_ambiguous_name_when_two_resellers_disagree() {
    let a = json!({"id": "a/mystery-1", "pricing": {"prompt": "0.000001", "completion": "0"}});
    let b = json!({"id": "b/mystery-1", "pricing": {"prompt": "0.000002", "completion": "0"}});
    let prices = catalog(json!([a, b])).unwrap();
    assert_eq!(prices.cost_micros("mystery-1", [1, 0, 0, 0]), None);
    assert_eq!(
        prices.cost_micros("a/mystery-1", [1_000_000, 0, 0, 0]),
        Some(1_000_000)
    );
}

#[test]
fn should_keep_a_name_when_a_dated_alias_has_the_same_price() {
    let mut dated = opus();
    dated["id"] = json!("anthropic/claude-opus-5.5-20260921");
    let prices = catalog(json!([opus(), dated])).unwrap();
    assert_eq!(
        prices.cost_micros("claude-opus-5-5", [1_000_000, 0, 0, 0]),
        Some(4_000_000)
    );
}

#[test]
fn should_skip_batch_variants_and_floating_aliases() {
    let batch = json!({"id": "anthropic/claude-opus-5.5:batch", "pricing": {"prompt": "0.000002", "completion": "0.00001"}});
    let alias = json!({"id": "~anthropic/claude-opus-latest", "pricing": {"prompt": "0.000002", "completion": "0.00001"}});
    assert!(catalog(json!([batch.clone(), alias.clone()])).is_none());
    let prices = catalog(json!([batch, opus(), alias])).unwrap();
    assert_eq!(
        prices.cost_micros("claude-opus-5-5", [1_000_000, 0, 0, 0]),
        Some(4_000_000)
    );
}

#[test]
fn should_skip_a_model_whose_rates_are_negative_or_unreadable() {
    let router = json!({"id": "openrouter/auto", "pricing": {"prompt": "-1", "completion": "-1"}});
    let garbled = json!({"id": "x/garbled", "pricing": {"prompt": 0.1, "completion": "0"}});
    let missing = json!({"id": "x/missing", "pricing": {"completion": "0"}});
    assert!(catalog(json!([router.clone(), garbled.clone(), missing.clone()])).is_none());
    let prices = catalog(json!([router, garbled, missing, opus()])).unwrap();
    assert_eq!(prices.cost_micros("openrouter/auto", [1, 0, 0, 0]), None);
}

#[test]
fn should_refuse_a_body_that_is_not_a_model_list() {
    for body in [
        json!({}),
        json!({"data": {}}),
        json!({"data": []}),
        json!("nope"),
        json!({"error": {"code": 500}}),
    ] {
        assert!(Catalog::parse(&body, 0).is_none(), "{body}");
    }
}
