use serde_json::Value;
use std::collections::HashMap;

pub const OPENROUTER_MODELS: &str = "https://openrouter.ai/api/v1/models";

#[derive(Debug, Clone, Copy, PartialEq)]
struct Rates {
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
struct Price {
    base: Rates,
    long: Option<(u64, Rates)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    pub fetched_at: i64,
    exact: HashMap<String, Price>,
    short: HashMap<String, Option<Price>>,
}

const FIRST_PARTY: [&str; 2] = ["anthropic", "openai"];

impl Catalog {
    /// Reads OpenRouter's `/api/v1/models` body. Returns None when it holds no usable price.
    pub fn parse(body: &Value, fetched_at: i64) -> Option<Catalog> {
        let mut exact = HashMap::new();
        let mut short: HashMap<String, (bool, Option<Price>)> = HashMap::new();
        for model in body["data"].as_array()? {
            let Some(id) = model["id"].as_str() else { continue };
            if id.contains(':') || id.starts_with('~') {
                continue;
            }
            let Some(price) = price(&model["pricing"]) else { continue };
            exact.insert(id.to_ascii_lowercase(), price.clone());
            let (vendor, _) = id.split_once('/').unwrap_or_default();
            let first_party = FIRST_PARTY.contains(&vendor);
            match short.get_mut(&key(id)) {
                None => {
                    short.insert(key(id), (first_party, Some(price)));
                }
                Some((true, _)) if !first_party => {}
                Some(slot) if first_party && !slot.0 => *slot = (true, Some(price)),
                Some(slot) if slot.1.as_ref() != Some(&price) => slot.1 = None,
                Some(_) => {}
            }
        }
        if exact.is_empty() {
            return None;
        }
        let short = short.into_iter().map(|(k, (_, price))| (k, price)).collect();
        Some(Catalog { fetched_at, exact, short })
    }

    /// Cost of one usage report at list price, in micro-dollars. `tokens` is input (uncached),
    /// output, cache read, cache write. None when the model or a used bucket has no price.
    pub fn cost_micros(&self, model: &str, tokens: [u64; 4]) -> Option<u64> {
        if tokens == [0; 4] {
            return Some(0);
        }
        let price = self
            .exact
            .get(&model.to_ascii_lowercase())
            .or_else(|| self.short.get(&key(model))?.as_ref())?;
        let [input, output, read, write] = tokens;
        let prompt = input.saturating_add(read).saturating_add(write);
        let rates = match price.long {
            Some((min, long)) if prompt >= min => long,
            _ => price.base,
        };
        let bucket = |n: u64, rate: Option<f64>| match (n, rate) {
            (0, _) => Some(0.0),
            (n, Some(rate)) => Some(n as f64 * rate),
            (_, None) => None,
        };
        let usd = bucket(input, Some(rates.input))?
            + bucket(output, Some(rates.output))?
            + bucket(read, rates.cache_read)?
            + bucket(write, rates.cache_write)?;
        Some((usd * 1_000_000.0).round() as u64)
    }
}

/// Lookup key shared by local model names and OpenRouter ids: no vendor prefix, no date
/// suffix, dots as dashes. `claude-opus-5-5` and `anthropic/claude-opus-5.5` meet here.
pub fn key(model: &str) -> String {
    let name = model.rsplit('/').next().unwrap_or(model).to_ascii_lowercase();
    let name = match name.rsplit_once('-') {
        Some((head, date)) if date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => &name,
    };
    name.replace('.', "-")
}

fn price(pricing: &Value) -> Option<Price> {
    let base = rates(pricing, None)?;
    let long = pricing["overrides"].as_array().and_then(|overrides| {
        overrides.iter().find_map(|o| {
            let only_size = o.as_object()?.keys().all(|k| !k.starts_with("utc_"));
            let min = o["min_prompt_tokens"].as_u64().filter(|_| only_size)?;
            Some((min, rates(o, Some(&base))?))
        })
    });
    Some(Price { base, long })
}

fn rates(value: &Value, fallback: Option<&Rates>) -> Option<Rates> {
    let rate = |name: &str| -> Option<Option<f64>> {
        match value.get(name) {
            None | Some(Value::Null) => Some(None),
            Some(v) => {
                let n: f64 = v.as_str()?.parse().ok()?;
                (n.is_finite() && n >= 0.0).then_some(Some(n))
            }
        }
    };
    let input = rate("prompt")?.or(fallback.map(|f| f.input))?;
    let output = rate("completion")?.or(fallback.map(|f| f.output))?;
    let cache_read = rate("input_cache_read")?.or(fallback.and_then(|f| f.cache_read));
    let cache_write = rate("input_cache_write")?.or(fallback.and_then(|f| f.cache_write));
    Some(Rates { input, output, cache_read, cache_write })
}
