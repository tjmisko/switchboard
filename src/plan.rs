//! Plan usage limits: samples from each provider and plan usage share estimates by session.

use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub provider: String,
    pub limit: String,
    pub label: String,
    pub model: Option<String>,
    pub at: i64,
    pub percent: f64,
    pub resets_at: Option<i64>,
}

impl Sample {
    pub fn id(&self) -> String {
        format!("{}:{}", self.provider, self.limit)
    }
}

pub fn claude_samples(body: &Value, at: i64) -> Vec<Sample> {
    let limits = body["limits"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    if !limits.is_empty() {
        return limits
            .iter()
            .filter_map(|limit| claude_limit(limit, at))
            .collect();
    }
    // Bodies without `limits[]` named each window by key. Anthropic now lists
    // every limit it enforces in `limits[]`, and these keys are null or repeat it.
    [
        ("five_hour", "5-hour", None),
        ("seven_day", "Weekly", None),
        ("seven_day_opus", "Weekly", Some("opus")),
        ("seven_day_sonnet", "Weekly", Some("sonnet")),
    ]
    .into_iter()
    .filter_map(|(key, label, model)| {
        let window = &body[key];
        let label = match model {
            Some(model) => format!("{label} · {}{}", model[..1].to_uppercase(), &model[1..]),
            None => label.into(),
        };
        Some(Sample {
            provider: "claude".into(),
            limit: key.into(),
            label,
            model: model.map(String::from),
            at,
            percent: percent(&window["utilization"])?,
            resets_at: timestamp(&window["resets_at"]),
        })
    })
    .collect()
}

fn claude_limit(limit: &Value, at: i64) -> Option<Sample> {
    let kind = limit["kind"]
        .as_str()
        .filter(|kind| !kind.is_empty() && kind.len() <= 64)?;
    let model = limit["scope"]["model"]["display_name"]
        .as_str()
        .filter(|name| !name.is_empty() && name.len() <= 64);
    let surface = limit["scope"]["surface"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 64);
    let mut key = kind.to_owned();
    let mut label = match limit["group"].as_str().unwrap_or(kind) {
        "weekly" => "Weekly".to_owned(),
        "session" | "five_hour" => "5-hour".to_owned(),
        other => other.replace('_', " "),
    };
    for part in [model, surface].into_iter().flatten() {
        key.push(':');
        key.push_str(&part.to_ascii_lowercase());
        label.push_str(" · ");
        label.push_str(part);
    }
    Some(Sample {
        provider: "claude".into(),
        limit: key,
        label,
        model: model.map(str::to_ascii_lowercase),
        at,
        percent: percent(&limit["percent"])?,
        resets_at: timestamp(&limit["resets_at"]),
    })
}

pub fn codex_samples(line: &Value) -> Vec<Sample> {
    let limits = &line["payload"]["rate_limits"];
    let Some(at) = timestamp(&line["timestamp"]) else {
        return Vec::new();
    };
    ["primary", "secondary"]
        .into_iter()
        .filter_map(|name| {
            let window = &limits[name];
            let minutes = window["window_minutes"].as_u64().filter(|m| *m > 0)?;
            let label = match minutes {
                300 => "5-hour".into(),
                10080 => "Weekly".into(),
                m => format!("{m}-minute"),
            };
            Some(Sample {
                provider: "codex".into(),
                limit: format!("window_{minutes}m"),
                label,
                model: None,
                at,
                percent: percent(&window["used_percent"])?,
                resets_at: window["resets_at"].as_i64().map(|s| s.saturating_mul(1000)),
            })
        })
        .collect()
}

// A publisher's feed in place of polling. Claude windows from
// the publisher's `limits[]` keep switchboard's ids, so history stays one series.
pub fn feed_samples(body: &Value) -> Vec<Sample> {
    let mut samples = Vec::new();
    let mut kinds = Vec::new();
    // A connection's `kind` is the provider. A second connection of a kind is skipped:
    // its readings would land in the first one's series.
    for connection in body["connections"].as_object().into_iter().flat_map(|c| c.values()) {
        let (Some(kind), Some(at), Some(windows)) = (
            connection["kind"].as_str(),
            connection["fetched_at"].as_i64(),
            connection["windows"].as_object(),
        ) else {
            continue;
        };
        if kinds.contains(&kind) {
            continue;
        }
        kinds.push(kind);
        let has_limits = windows.keys().any(|key| key.starts_with("limit:"));
        for (key, window) in windows {
            let limit = match key.strip_prefix("limit:") {
                Some(limit) => limit,
                None if has_limits => continue,
                None => key.as_str(),
            };
            samples.extend(feed_sample(kind, limit, window, at));
        }
    }
    samples
}

fn feed_sample(provider: &str, limit: &str, window: &Value, at: i64) -> Option<Sample> {
    if limit.is_empty() || limit.len() > 200 {
        return None;
    }
    let label = window["label"]
        .as_str()
        .filter(|label| !label.is_empty() && label.len() <= 200)?;
    Some(Sample {
        provider: provider.into(),
        limit: limit.into(),
        label: label.into(),
        model: window["model"]
            .as_str()
            .filter(|model| !model.is_empty() && model.len() <= 64)
            .map(String::from),
        at,
        percent: percent(&window["percent"])?,
        resets_at: window["resets_at"].as_i64(),
    })
}

fn percent(value: &Value) -> Option<f64> {
    value.as_f64().filter(|p| p.is_finite() && *p >= 0.0)
}

fn timestamp(value: &Value) -> Option<i64> {
    let text = value.as_str()?;
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.timestamp_millis())
}

const RESET_JITTER_MS: i64 = 60 * 60 * 1000;

pub struct Spend<'a> {
    pub at: i64,
    pub provider: &'a str,
    pub model: &'a str,
    pub session: &'a str,
    pub weight: u64,
}

#[derive(Debug, Default, PartialEq)]
pub struct Shares {
    pub sessions: BTreeMap<String, BTreeMap<String, f64>>,
    pub unattributed: BTreeMap<String, f64>,
}

pub fn attribute(samples: &[Sample], spends: &[Spend], from: i64) -> Shares {
    let mut series: HashMap<String, Vec<&Sample>> = HashMap::new();
    for sample in samples {
        series.entry(sample.id()).or_default().push(sample);
    }
    let mut shares = Shares::default();
    for (id, mut readings) in series {
        readings.sort_by_key(|sample| sample.at);
        for pair in readings.windows(2) {
            let (before, after) = (pair[0], pair[1]);
            if after.at <= from {
                continue;
            }
            let same_window = match (before.resets_at, after.resets_at) {
                (Some(a), Some(b)) => (a - b).abs() < RESET_JITTER_MS,
                (a, b) => a == b,
            };
            let rise = if same_window {
                after.percent - before.percent
            } else {
                after.percent
            };
            if rise <= 0.0 {
                continue;
            }
            let matching: Vec<&Spend> = spends
                .iter()
                .filter(|spend| {
                    spend.at > before.at
                        && spend.at <= after.at
                        && spend.provider == after.provider
                        && after.model.as_ref().is_none_or(|model| {
                            spend.model.to_ascii_lowercase().contains(model.as_str())
                        })
                })
                .collect();
            let total: u64 = matching.iter().map(|spend| spend.weight).sum();
            if total == 0 {
                *shares.unattributed.entry(id.clone()).or_default() += rise;
                continue;
            }
            for spend in matching {
                *shares
                    .sessions
                    .entry(spend.session.to_owned())
                    .or_default()
                    .entry(id.clone())
                    .or_default() += rise * spend.weight as f64 / total as f64;
            }
        }
    }
    shares
}

pub fn latest(samples: &[Sample], before: i64) -> Vec<&Sample> {
    let mut newest: BTreeMap<String, &Sample> = BTreeMap::new();
    for sample in samples.iter().filter(|sample| sample.at < before) {
        let id = sample.id();
        if newest.get(&id).is_none_or(|have| have.at < sample.at) {
            newest.insert(id, sample);
        }
    }
    newest.into_values().collect()
}

#[cfg(feature = "dashboard")]
pub use poll::{backoff, limited, poll, read_feed};

#[cfg(feature = "dashboard")]
mod poll {
    use super::{Sample, claude_samples, codex_samples, feed_samples};
    use serde_json::Value;
    use std::{
        io::{Read, Seek, SeekFrom},
        path::{Path, PathBuf},
        time::Duration,
    };
    use tokio::io::AsyncWriteExt;

    const EVERY: Duration = Duration::from_secs(5 * 60);
    const FEED_EVERY: Duration = Duration::from_secs(60);
    const CLAUDE_USAGE: &str = "https://api.anthropic.com/api/oauth/usage";
    const ROLLOUT_TAIL: u64 = 1 << 20;
    const MAX_BACKOFF: Duration = Duration::from_secs(6 * 60 * 60);

    enum Fetched {
        Samples(Vec<Sample>),
        Limited(Option<Duration>),
        Failed,
    }

    // The wait after a 429: the server's Retry-After when it sends one, else double the last wait.
    pub fn backoff(last: Duration, retry_after: Option<Duration>) -> Duration {
        retry_after.unwrap_or(last * 2).clamp(EVERY, MAX_BACKOFF)
    }

    // `Some` when the status line says 429, holding Retry-After in seconds when sent.
    pub fn limited(stderr: &str) -> Option<Option<Duration>> {
        let line = stderr
            .lines()
            .find_map(|line| line.strip_prefix("status "))?;
        let mut parts = line.split_whitespace();
        (parts.next()? == "429").then(|| {
            parts
                .next()
                .and_then(|s| s.parse().ok())
                .map(Duration::from_secs)
        })
    }

    pub async fn poll(history: PathBuf, feed: Option<PathBuf>) {
        if let Some(feed) = feed {
            return follow(feed, history).await;
        }
        let mut tick = tokio::time::interval(EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut wait = EVERY;
        let mut next_claude = tokio::time::Instant::now();
        loop {
            tick.tick().await;
            let mut samples = Vec::new();
            if tokio::time::Instant::now() >= next_claude {
                match claude().await {
                    Fetched::Samples(fetched) => {
                        wait = EVERY;
                        samples = fetched;
                    }
                    Fetched::Limited(retry_after) => {
                        wait = backoff(wait, retry_after);
                        eprintln!(
                            "switchboard: plan usage rate limited; next try in {} min",
                            wait.as_secs() / 60
                        );
                    }
                    Fetched::Failed => {}
                }
                next_claude = tokio::time::Instant::now() + wait;
            }
            samples.extend(tokio::task::spawn_blocking(codex).await.unwrap_or_default());
            save(&history, samples).await;
        }
    }

    // Reads the publisher's file instead of asking Anthropic or scanning Codex rollouts.
    async fn follow(feed: PathBuf, history: PathBuf) {
        let mut tick = tokio::time::interval(FEED_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut warned = String::new();
        loop {
            tick.tick().await;
            let path = feed.clone();
            match tokio::task::spawn_blocking(move || read_feed(&path)).await {
                Ok(Ok(samples)) => {
                    warned.clear();
                    save(&history, samples).await;
                }
                Ok(Err(warning)) if warning != warned => {
                    eprintln!("switchboard: {warning}");
                    warned = warning;
                }
                _ => {}
            }
        }
    }

    // The samples in the feed file, or the warning to log once.
    pub fn read_feed(feed: &Path) -> Result<Vec<Sample>, String> {
        let body = std::fs::read(feed)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .ok_or_else(|| format!("plan feed {} unreadable; waiting for it", feed.display()))?;
        let samples = feed_samples(&body);
        if samples.is_empty() {
            return Err(format!("plan feed {} lists no windows", feed.display()));
        }
        Ok(samples)
    }

    async fn save(history: &Path, samples: Vec<Sample>) {
        if samples.is_empty() {
            return;
        }
        let path = history.to_path_buf();
        let written = tokio::task::spawn_blocking(move || -> rusqlite::Result<()> {
            let mut conn = crate::history::open(&path)?;
            conn.busy_timeout(Duration::from_secs(10))?;
            crate::history::write_plan(&mut conn, &samples)
        })
        .await;
        if let Ok(Err(error)) = written {
            eprintln!("switchboard: plan usage not saved: {error}");
        }
    }

    async fn claude() -> Fetched {
        let url = std::env::var("SWITCHBOARD_PLAN_URL").unwrap_or_else(|_| CLAUDE_USAGE.into());
        if url.is_empty() || url.contains('"') {
            return Fetched::Failed;
        }
        let Some(token) = tokio::task::spawn_blocking(token).await.ok().flatten() else {
            return Fetched::Failed;
        };
        let config = format!(
            "url = \"{url}\"\nheader = \"Authorization: Bearer {token}\"\nheader = \"anthropic-beta: oauth-2025-04-20\"\n"
        );
        let child = tokio::process::Command::new("curl")
            .args([
                "-sSf",
                "--max-time",
                "15",
                "--max-filesize",
                "1048576",
                "--config",
                "-",
            ])
            .args([
                "--write-out",
                "%{stderr}status %{http_code} %header{retry-after}\n",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn();
        let mut child = match child {
            Ok(child) => child,
            Err(error) => {
                eprintln!("switchboard: plan usage fetch failed: curl: {error}");
                return Fetched::Failed;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(config.as_bytes()).await;
        }
        let Ok(output) = child.wait_with_output().await else {
            return Fetched::Failed;
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if let Some(retry_after) = limited(&stderr) {
                return Fetched::Limited(retry_after);
            }
            eprintln!("switchboard: plan usage fetch failed: {}", stderr.trim());
            return Fetched::Failed;
        }
        let now = chrono::Utc::now().timestamp_millis();
        Fetched::Samples(
            serde_json::from_slice(&output.stdout)
                .map(|body: Value| claude_samples(&body, now))
                .unwrap_or_default(),
        )
    }

    fn token() -> Option<String> {
        let path = std::env::var_os("SWITCHBOARD_CLAUDE_CREDENTIALS")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("CLAUDE_CONFIG_DIR")
                    .map(|dir| PathBuf::from(dir).join(".credentials.json"))
            })
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                    .join(".claude/.credentials.json")
            });
        let text = std::fs::read(path).ok().or_else(keychain)?;
        let oauth = serde_json::from_slice::<Value>(&text).ok()?["claudeAiOauth"].take();
        let expired = oauth["expiresAt"]
            .as_i64()
            .is_some_and(|at| at <= chrono::Utc::now().timestamp_millis());
        let token = oauth["accessToken"].as_str()?;
        let safe = !token.is_empty()
            && token.len() <= 4096
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.~+/=".contains(&b));
        (safe && !expired).then(|| token.to_owned())
    }

    #[cfg(target_os = "macos")]
    fn keychain() -> Option<Vec<u8>> {
        let output = std::process::Command::new("security")
            .args([
                "find-generic-password",
                "-s",
                "Claude Code-credentials",
                "-w",
            ])
            .output()
            .ok()?;
        output.status.success().then_some(output.stdout)
    }

    #[cfg(not(target_os = "macos"))]
    fn keychain() -> Option<Vec<u8>> {
        None
    }

    fn codex() -> Vec<Sample> {
        let home = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex")
            });
        newest_rollouts(&home.join("sessions"), 8)
            .iter()
            .find_map(|path| last_rate_limits(path))
            .unwrap_or_default()
    }

    fn sorted_desc(dir: &Path) -> Vec<PathBuf> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        entries.sort_unstable_by(|a, b| b.cmp(a));
        entries
    }

    pub(super) fn newest_rollouts(sessions: &Path, limit: usize) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for year in sorted_desc(sessions).into_iter().filter(|p| p.is_dir()) {
            for month in sorted_desc(&year).into_iter().filter(|p| p.is_dir()) {
                for day in sorted_desc(&month).into_iter().filter(|p| p.is_dir()) {
                    for file in sorted_desc(&day) {
                        if file.extension().is_some_and(|e| e == "jsonl") {
                            out.push(file);
                            if out.len() >= limit {
                                return out;
                            }
                        }
                    }
                }
            }
        }
        out
    }

    pub(super) fn last_rate_limits(path: &Path) -> Option<Vec<Sample>> {
        let mut file = std::fs::File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(ROLLOUT_TAIL)))
            .ok()?;
        let mut tail = Vec::new();
        file.take(ROLLOUT_TAIL).read_to_end(&mut tail).ok()?;
        tail.split(|b| *b == b'\n')
            .rev()
            .filter(|line| line.windows(13).any(|w| w == b"\"rate_limits\""))
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .map(|line| codex_samples(&line))
            .find(|samples| !samples.is_empty())
    }
}

#[cfg(feature = "dashboard")]
pub fn newest_rollouts(sessions: &std::path::Path, limit: usize) -> Vec<std::path::PathBuf> {
    poll::newest_rollouts(sessions, limit)
}

#[cfg(feature = "dashboard")]
pub fn last_rate_limits(path: &std::path::Path) -> Option<Vec<Sample>> {
    poll::last_rate_limits(path)
}
