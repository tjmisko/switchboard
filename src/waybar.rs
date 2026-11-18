use crate::{config, process, sys};
use serde_json::Value;
use std::{
    io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub fn hidden_flag() -> Option<PathBuf> {
    std::env::var_os("SWITCHBOARD_WAYBAR_HIDDEN_FLAG")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub fn visible(flag: Option<&Path>) -> bool {
    !flag.is_some_and(Path::exists)
}

pub fn combined() -> bool {
    std::env::var("SWITCHBOARD_WAYBAR_COMBINED").is_ok_and(|value| value == "1")
}

pub fn write_ready(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = path.with_extension(format!(
        "next.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

pub fn slot(index: usize) -> io::Result<String> {
    if index >= 10 {
        return Err(io::Error::other("Waybar slot must be 0..9"));
    }
    let dir = config::runtime_dir();
    if index == 0 {
        let stat = sys::stat(std::process::id() as i32)?
            .ok_or_else(|| io::Error::other("own process is missing"))?;
        if let Some(parent) = process::key_for_pid(stat.ppid)
            && sys::stat(parent.pid).is_ok_and(|s| s.is_some_and(|s| s.comm == "waybar"))
        {
            let _ = write_ready(
                &dir.join("waybar.ready"),
                format!("{} {}\n", parent.pid, parent.starttime).as_bytes(),
            );
        }
    }
    std::fs::read_to_string(dir.join(format!("slot-{index}.json")))
}

pub fn slot_selector(index: usize) -> io::Result<String> {
    let row: Value = serde_json::from_str(&slot(index)?).unwrap_or_default();
    row["selector"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| io::Error::other("slot unavailable"))
}

/// The Waybar publisher signals Waybar through pidfds, so it exists on Linux only.
#[cfg(target_os = "linux")]
mod publisher {
    use super::*;
    use crate::{
        present::{self, Projects},
        process::ProcessKey,
    };
    use rustix::process::Signal;
    use serde_json::json;
    use std::{
        collections::HashMap, os::fd::OwnedFd, os::unix::fs::PermissionsExt, time::Duration,
    };
    use tokio::io::unix::AsyncFd;

    fn open_pidfd(key: ProcessKey) -> io::Result<OwnedFd> {
        let fd = sys::linux::pidfd_open(key.pid)?;
        if process::key_for_pid(key.pid) != Some(key) {
            return Err(io::Error::other("process lifetime ended"));
        }
        Ok(fd)
    }

    fn ready(dir: &Path) -> Option<(ProcessKey, OwnedFd)> {
        let line = std::fs::read_to_string(dir.join("waybar.ready")).ok()?;
        let (pid, start) = line.trim().split_once(' ')?;
        let key = process::key_for_pid(pid.parse().ok()?)?;
        if key.starttime != start.parse::<u64>().ok()? {
            return None;
        }
        let stat = sys::stat(key.pid).ok()??;
        if stat.comm != "waybar" {
            return None;
        }
        Some((key, open_pidfd(key).ok()?))
    }

    const WATCHED_FILES: &[&[u8]] = &[
        b"live.json",
        b"display-mode",
        b"waybar.ready",
        b"projects.json",
        b"waybar.refresh",
    ];

    pub async fn run() -> io::Result<()> {
        let dir = config::runtime_dir();
        let state = config::state_dir();
        for path in [&dir, &state] {
            std::fs::create_dir_all(path)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
        }
        let lock = std::fs::File::create(dir.join("waybar.lock"))?;
        lock.try_lock()
            .map_err(|_| io::Error::other("Waybar publisher already running"))?;
        let owner = process::key_for_pid(std::process::id() as i32)
            .ok_or_else(|| io::Error::other("publisher identity"))?;
        let names_dir = crate::names::path()
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let _ = std::fs::create_dir_all(&names_dir);
        let hidden = hidden_flag();
        let mut watched_dirs = vec![dir.as_path(), state.as_path(), names_dir.as_path()];
        let mut watched_files: Vec<Vec<u8>> = WATCHED_FILES.iter().map(|name| name.to_vec()).collect();
        if let Some(flag) = hidden.as_deref()
            && let (Some(parent), Some(name)) = (flag.parent(), flag.file_name())
        {
            watched_dirs.push(parent);
            watched_files.push(name.as_encoded_bytes().to_vec());
        }
        let notify = sys::linux::watch_dirs(&watched_dirs, watched_files)?;
        let mut files = HashMap::<PathBuf, Vec<u8>>::new();
        let mut dirty = [true; 10];
        let mut previous_ready = None;
        let mut child: Option<tokio::process::Child> = None;
        let mut daemon: Option<AsyncFd<OwnedFd>> = None;
        let mut daemon_key = None;
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let combined = combined();
        let no_launch = std::env::var_os("SWITCHBOARD_WAYBAR_NO_LAUNCH").is_some();
        loop {
            let feed = present::read(&config::feed_path()).unwrap_or_default();
            let key = present::live_owner(&feed);
            if key != daemon_key {
                daemon = key.and_then(process::open_watch);
                daemon_key = key;
            }
            let mode = present::mode()?;
            let visible = visible(hidden.as_deref());
            let connected = key.is_some();
            let cells = if connected {
                present::cells(&feed, &Projects::load(), chrono::Utc::now().timestamp_millis())
            } else {
                Vec::new()
            };
            let wants_bottom = mode == "chips" && visible && !cells.is_empty();
            let mut outputs = vec![
                (
                    dir.join("display.json"),
                    format!("{}\n", present::frame(&cells, &mode, connected, visible, owner)).into_bytes(),
                ),
                (
                    dir.join("waybar-circles.ini"),
                    present::circles(&cells, &mode, connected, visible, owner).into_bytes(),
                ),
            ];
            for (index, slot) in present::slots(&cells, present::slot_width()).iter().enumerate() {
                let path = dir.join(format!("slot-{index}.json"));
                let bytes = format!("{slot}\n").into_bytes();
                if files.get(&path) != Some(&bytes) {
                    dirty[index] = true;
                }
                outputs.push((path, bytes));
            }
            for (path, bytes) in outputs {
                if files.get(&path) != Some(&bytes) {
                    config::atomic(&path, &bytes)?;
                    files.insert(path, bytes);
                }
            }
            if let Some(process) = child.as_mut()
                && process.try_wait()?.is_some()
            {
                child = None;
            }
            if !combined && !no_launch {
                if wants_bottom && child.is_none() {
                    let config = std::env::var_os("SWITCHBOARD_WAYBAR_CONFIG")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| config::config_home().join("waybar/claude.switchboard.jsonc"));
                    let mut cmd = tokio::process::Command::new("waybar");
                    cmd.args(["-c"]).arg(config).kill_on_drop(true);
                    child = Some(cmd.spawn()?);
                } else if !wants_bottom && let Some(mut process) = child.take() {
                    process.kill().await?;
                    process.wait().await?;
                }
            }
            if let Some((key, fd)) = ready(&dir) {
                if previous_ready != Some(key) {
                    dirty.fill(true);
                    previous_ready = Some(key);
                }
                if combined && !no_launch {
                    let previous: Value = std::fs::read(dir.join("bottom-visible.json"))
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok())
                        .unwrap_or(Value::Null);
                    let shown = previous["pid"] == key.pid
                        && previous["starttime"] == key.starttime
                        && previous["visible"] == true;
                    if shown != wants_bottom {
                        sys::linux::pidfd_send_signal(&fd, Signal::USR2)?;
                        config::atomic(
                            &dir.join("bottom-visible.json"),
                            json!({"pid":key.pid,"starttime":key.starttime,"visible":wants_bottom})
                                .to_string()
                                .as_bytes(),
                        )?;
                    }
                }
                if !no_launch {
                    for (index, pending) in dirty.iter_mut().enumerate() {
                        if *pending {
                            // SAFETY: 35..=44 are valid non-zero signal numbers; the signal is only sent to waybar,
                            // never raised, blocked or handled in this process.
                            let signal = unsafe { Signal::from_raw_unchecked(35 + index as i32) };
                            if sys::linux::pidfd_send_signal(&fd, signal).is_ok() {
                                *pending = false;
                            }
                        }
                    }
                }
            }
            tokio::select! {
                result = notify.changed() => {
                    if !result? { continue; }
                },
                _ = async { match daemon.as_ref() { Some(fd) => { let _ = fd.readable().await; }, None => std::future::pending().await } } => { daemon = None; daemon_key = None; },
                _ = tokio::time::sleep(Duration::from_secs(2)) => {},
                _ = tokio::signal::ctrl_c() => break,
                _ = term.recv() => break,
            }
        }
        if let Some(mut process) = child {
            process.kill().await?;
            process.wait().await?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub use publisher::run;
