//! `switchboard stream`: live view for a hub to read over ssh

use crate::{config, present};
use serde_json::{Value, json};
use std::{collections::HashMap, io, time::Duration};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    time::Instant,
};

pub const MAX_LINE: usize = 1 << 20;
pub const HEARTBEAT: Duration = Duration::from_secs(10);
#[cfg(not(target_os = "linux"))]
const POLL: Duration = Duration::from_millis(250);

pub fn read_live_view() -> Option<(Value, crate::process::ProcessKey)> {
    let bytes = std::fs::read(config::feed_path()).ok()?;
    let view: Value = serde_json::from_slice(&bytes).ok()?;
    let owner = present::live_owner(&present::Feed::from_json(&view))?;
    Some((view, owner))
}

pub use crate::sys::hostname;

pub fn snapshot_line(view: &Value, hostname: &str, forced: bool) -> String {
    let mut view = view.clone();
    view["hostname"] = hostname.into();
    if forced {
        view["forced"] = true.into();
    }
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

pub fn heartbeat_line(hostname: &str, at: i64, forced: bool) -> String {
    let mut line = json!({"v": 2, "heartbeat": true, "hostname": hostname, "generated_at": at});
    if forced {
        line["forced"] = true.into();
    }
    line.to_string()
}

pub fn mark_reattach(view: &mut Value, reattachable: &mut impl FnMut(i64, u64) -> bool) {
    let Some(targets) = view.get_mut("targets").and_then(Value::as_array_mut) else {
        return;
    };
    for target in targets.iter_mut().filter(|t| t["remote"] != true) {
        let (Some(pid), Some(starttime)) = (target["pid"].as_i64(), target["starttime"].as_u64())
        else {
            continue;
        };
        if reattachable(pid, starttime) {
            target["reattach"] = true.into();
        }
    }
}

// `next` returns the view at once on its first call, and after that only when it may
// have changed. `None` is a view that is unavailable.
pub async fn stream<W: AsyncWrite + Unpin>(
    mut next: impl AsyncFnMut() -> io::Result<Option<Value>>,
    hostname: &str,
    forced: bool,
    mut out: W,
    heartbeat: Duration,
) -> io::Result<()> {
    let mut last: Option<String> = None;
    let mut live = false;
    let mut written = Instant::now();
    loop {
        let text = tokio::select! {
            view = next() => {
                let line = view?.map(|view| snapshot_line(&view, hostname, forced));
                live = line.is_some();
                match line {
                    Some(line) if last.as_ref() != Some(&line) => {
                        last = Some(line.clone());
                        line
                    }
                    _ => continue,
                }
            }
            _ = tokio::time::sleep_until(written + heartbeat), if live => {
                heartbeat_line(hostname, chrono::Utc::now().timestamp_millis(), forced)
            }
        };
        out.write_all(format!("{text}\n").as_bytes()).await?;
        out.flush().await?;
        written = Instant::now();
    }
}

#[cfg(target_os = "linux")]
struct FeedWatch(crate::sys::linux::DirWatch);

#[cfg(target_os = "linux")]
impl FeedWatch {
    fn new() -> io::Result<FeedWatch> {
        let names = vec![b"live.json".to_vec()];
        crate::sys::linux::watch_dirs(&[config::runtime_dir().as_path()], names).map(FeedWatch)
    }

    async fn changed(&self) -> io::Result<()> {
        while !self.0.changed().await? {}
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
struct FeedWatch;

#[cfg(not(target_os = "linux"))]
impl FeedWatch {
    fn new() -> io::Result<FeedWatch> {
        Ok(FeedWatch)
    }

    async fn changed(&self) -> io::Result<()> {
        tokio::time::sleep(POLL).await;
        Ok(())
    }
}

async fn exited(publisher: Option<&crate::sys::ExitWatch>) {
    match publisher {
        Some(publisher) => drop(publisher.readable().await),
        None => std::future::pending().await,
    }
}

pub async fn run() -> io::Result<()> {
    let feed = FeedWatch::new()?;
    if read_live_view().is_none() {
        return Err(io::Error::other("Switchboard daemon is not running"));
    }
    let mut known: HashMap<(i64, u64), bool> = HashMap::new();
    let mut source = move || {
        let (mut view, owner) = read_live_view()?;
        let publisher = crate::process::open_watch(owner)?;
        let mut seen = HashMap::new();
        mark_reattach(&mut view, &mut |pid, starttime| {
            let answer = *known
                .entry((pid, starttime))
                .or_insert_with(|| reattachable(pid, starttime));
            seen.insert((pid, starttime), answer);
            answer
        });
        known = seen;
        Some((view, publisher))
    };
    let mut publisher = None;
    let mut started = false;
    let next = async move || -> io::Result<Option<Value>> {
        if std::mem::replace(&mut started, true) {
            tokio::select! {
                changed = feed.changed() => changed?,
                _ = exited(publisher.as_ref()) => {
                    publisher = None;
                    return Ok(None);
                }
            }
        }
        let (view, watch) = source().unzip();
        publisher = watch;
        Ok(view)
    };
    let forced = std::env::var_os("SSH_ORIGINAL_COMMAND").is_some();
    stream(next, &hostname(), forced, tokio::io::stdout(), HEARTBEAT).await
}

fn reattachable(pid: i64, starttime: u64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    crate::reattach::reattachable(crate::process::ProcessKey {
        pid,
        starttime,
        boot: crate::process::boot_id(),
    })
}
