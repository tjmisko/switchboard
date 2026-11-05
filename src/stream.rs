use crate::{config, waybar};
use serde_json::{Value, json};
use std::{io, time::Duration};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    time::Instant,
};

pub const MAX_LINE: usize = 1 << 20;
pub const HEARTBEAT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(250);

pub fn read_live_view() -> Option<Value> {
    let bytes = std::fs::read(config::feed_path()).ok()?;
    let view: Value = serde_json::from_slice(&bytes).ok()?;
    waybar::live_owner(&view)?;
    Some(view)
}

pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .unwrap_or_default()
}

pub fn snapshot_line(view: &Value, hostname: &str) -> String {
    let mut view = view.clone();
    view["hostname"] = hostname.into();
    if let Some(targets) = view["targets"].as_array_mut() {
        targets.retain(|t| t["remote"] != true);
    }
    let rows = view["targets"].as_array().cloned().unwrap_or_default();
    view["targets"] = Value::Array(Vec::new());
    let before = view["omitted"].as_u64().unwrap_or(0);
    let budget = MAX_LINE.saturating_sub(view.to_string().len() + 32);
    let mut used = 0;
    let kept: Vec<Value> = rows
        .iter()
        .take_while(|row| {
            used += row.to_string().len() + 1;
            used <= budget
        })
        .cloned()
        .collect();
    view["omitted"] = (before + (rows.len() - kept.len()) as u64).into();
    view["targets"] = Value::Array(kept);
    view.to_string()
}

pub fn heartbeat_line(hostname: &str, at: i64) -> String {
    json!({"v": 2, "heartbeat": true, "hostname": hostname, "generated_at": at}).to_string()
}

pub async fn stream<W: AsyncWrite + Unpin>(
    source: impl Fn() -> Option<Value>,
    hostname: &str,
    mut out: W,
    poll: Duration,
    heartbeat: Duration,
) -> io::Result<()> {
    let mut last: Option<String> = None;
    let mut written = Instant::now();
    loop {
        if let Some(view) = source() {
            let line = snapshot_line(&view, hostname);
            let changed = last.as_deref() != Some(line.as_str());
            if changed || written.elapsed() >= heartbeat {
                let text = if changed {
                    line.clone()
                } else {
                    heartbeat_line(hostname, chrono::Utc::now().timestamp_millis())
                };
                out.write_all(format!("{text}\n").as_bytes()).await?;
                out.flush().await?;
                written = Instant::now();
                last = Some(line);
            }
        }
        tokio::time::sleep(poll).await;
    }
}

pub async fn run() -> io::Result<()> {
    if read_live_view().is_none() {
        return Err(io::Error::other("switchboard daemon is not running"));
    }
    stream(read_live_view, &hostname(), tokio::io::stdout(), POLL, HEARTBEAT).await
}
