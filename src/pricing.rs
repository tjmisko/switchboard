//! Model list prices and the cost estimate made from them.

use crate::{Harness, model::events::Usage};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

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
    by_vendor: HashMap<(String, String), Price>,
}

const FIRST_PARTY: [&str; 2] = ["anthropic", "openai"];

impl Catalog {
    pub fn parse(body: &Value, fetched_at: i64) -> Option<Catalog> {
        let mut exact = HashMap::new();
        let mut short: HashMap<String, (bool, Option<Price>)> = HashMap::new();
        let mut by_vendor = HashMap::new();
        for model in body["data"].as_array()? {
            let Some(id) = model["id"].as_str() else {
                continue;
            };
            if id.contains(':') || id.starts_with('~') {
                continue;
            }
            let Some(price) = price(&model["pricing"]) else {
                continue;
            };
            exact.insert(id.to_ascii_lowercase(), price.clone());
            let (vendor, _) = id.split_once('/').unwrap_or_default();
            let first_party = FIRST_PARTY.contains(&vendor);
            if !vendor.is_empty() {
                by_vendor.insert((vendor.to_ascii_lowercase(), key(id)), price.clone());
            }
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
        let short = short
            .into_iter()
            .map(|(k, (_, price))| (k, price))
            .collect();
        Some(Catalog {
            fetched_at,
            exact,
            short,
            by_vendor,
        })
    }

    pub fn cost_micros(&self, model: &str, tokens: [u64; 4]) -> Option<u64> {
        self.cost_micros_for(None, model, tokens)
    }

    pub fn cost_micros_for(
        &self,
        provider: Option<&str>,
        model: &str,
        tokens: [u64; 4],
    ) -> Option<u64> {
        if tokens == [0; 4] {
            return Some(0);
        }
        let by_provider = provider.and_then(|provider| {
            self.by_vendor
                .get(&(provider.to_ascii_lowercase(), key(model)))
        });
        let price = by_provider
            .or_else(|| self.exact.get(&model.to_ascii_lowercase()))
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

pub fn key(model: &str) -> String {
    let name = model
        .rsplit('/')
        .next()
        .unwrap_or(model)
        .to_ascii_lowercase();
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
    Some(Rates {
        input,
        output,
        cache_read,
        cache_write,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Plan = 0,
    Metered = 1,
}

impl Route {
    pub fn name(self) -> &'static str {
        match self {
            Route::Plan => "plan",
            Route::Metered => "metered",
        }
    }

    pub fn parse(name: &str) -> Option<Route> {
        [Route::Plan, Route::Metered]
            .into_iter()
            .find(|route| route.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Billing {
    pub route: Route,
    pub harness: Harness,
    pub dir: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub off: bool,
    pub billing: Vec<Billing>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Session<'a> {
    pub harness: Option<Harness>,
    pub cwd: Option<&'a Path>,
    pub provider: Option<&'a str>,
}

pub fn configured(billing: &[Billing], harness: Harness, cwd: Option<&Path>) -> Option<Route> {
    let lines = || billing.iter().filter(move |line| line.harness == harness);
    let by_dir = lines()
        .filter_map(|line| {
            let dir = line.dir.as_deref()?;
            cwd?.starts_with(dir)
                .then_some((dir.components().count(), line.route))
        })
        .max_by_key(|(depth, _)| *depth);
    if let Some((_, route)) = by_dir {
        return Some(route);
    }
    lines()
        .find(|line| line.dir.is_none())
        .map(|line| line.route)
}

pub fn route(billing: &[Billing], session: &Session, report: &Usage) -> Route {
    let Some(harness) = session.harness else {
        return match report.cost_micros {
            Some(_) => Route::Metered,
            None => Route::Plan,
        };
    };
    if let Some(route) = configured(billing, harness, session.cwd) {
        return route;
    }
    let provider = report.provider.as_deref().or(session.provider);
    if crate::adapter::metered_backend(harness, provider, &report.model) || harness.rules().metered
    {
        return Route::Metered;
    }
    Route::Plan
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Reported,
    Catalog,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    pub micros: Option<u64>,
    pub source: Source,
}

pub fn estimate(prices: Option<&Catalog>, report: &Usage, provider: Option<&str>) -> Cost {
    if let Some(micros) = report.cost_micros {
        return Cost {
            micros: Some(micros),
            source: Source::Reported,
        };
    }
    let priced = prices.and_then(|prices| {
        prices.cost_micros_for(
            report.provider.as_deref().or(provider),
            &report.model,
            report.tokens,
        )
    });
    match priced {
        Some(micros) => Cost {
            micros: Some(micros),
            source: Source::Catalog,
        },
        None => Cost {
            micros: None,
            source: Source::Unknown,
        },
    }
}

pub fn load_cached(path: &Path) -> Option<Catalog> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let at = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    let body = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Catalog::parse(&body, at)
}

pub fn source() -> String {
    std::env::var("SWITCHBOARD_PRICES_URL")
        .ok()
        .or_else(|| crate::config::prices().unwrap_or_default())
        .unwrap_or_else(|| OPENROUTER_MODELS.into())
}

pub fn settings() -> Settings {
    crate::config::pricing().unwrap_or_default()
}

pub fn file(source: &str) -> Option<&Path> {
    (!matches!(source, "" | "off") && !source.contains("://")).then(|| Path::new(source))
}

pub fn cache_path() -> std::path::PathBuf {
    match file(&source()) {
        Some(path) => path.to_owned(),
        None => crate::config::state_dir().join("openrouter-models.json"),
    }
}
