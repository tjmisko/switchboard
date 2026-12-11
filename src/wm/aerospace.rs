// AeroSpace: windows on its virtual workspaces, through the `aerospace` CLI.

use crate::route::Marker;
use serde_json::Value;

pub const AEROSPACE_FORMAT: &str = "%{window-id} %{app-pid} %{window-title} %{workspace}";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AeroWindow {
    pub id: u32,
    pub pid: i32,
    pub title: String,
    pub workspace: String,
}

fn number<T: std::str::FromStr + TryFrom<u64>>(value: &Value) -> Option<T> {
    match value {
        Value::Number(n) => n.as_u64().and_then(|n| T::try_from(n).ok()),
        Value::String(s) if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) => {
            s.parse().ok()
        }
        _ => None,
    }
}

fn parse_window(entry: &Value) -> Option<AeroWindow> {
    let id: u32 = number(&entry["window-id"]).filter(|id| *id > 0)?;
    let pid: i32 = number(&entry["app-pid"]).filter(|pid| *pid > 0)?;
    let text = |key: &str| entry[key].as_str().unwrap_or_default().to_owned();
    Some(AeroWindow {
        id,
        pid,
        title: text("window-title"),
        workspace: text("workspace"),
    })
}

pub fn parse_aerospace_windows(json: &Value) -> Vec<AeroWindow> {
    json.as_array()
        .map(|entries| entries.iter().filter_map(parse_window).collect())
        .unwrap_or_default()
}

// `list-windows --focused --json` is a one-element array.
pub fn parse_aerospace_focused(json: &Value) -> Option<AeroWindow> {
    let mut windows = parse_aerospace_windows(json).into_iter();
    match (windows.next(), windows.next()) {
        (Some(window), None) => Some(window),
        _ => None,
    }
}

// The AeroSpace window behind a desktop address. A marker must fit exactly one window;
// an app-level address takes the app's first listed window, so its workspace comes forward.
pub fn aerospace_window_for(windows: &[AeroWindow], address: &str) -> Option<u32> {
    let Some((pid, marker)) = super::parse_ax_address(address) else {
        let pid = super::parse_app_address(address)?;
        return windows.iter().find(|w| w.pid == pid).map(|w| w.id);
    };
    let marker = Marker::parse(marker)?;
    let fits: Vec<u32> = windows
        .iter()
        .filter(|w| w.pid == pid && Marker::trailing(&w.title) == Some(marker))
        .map(|w| w.id)
        .collect();
    match fits[..] {
        [id] => Some(id),
        _ => None,
    }
}

// Publishes the active address after each event line; returns when the stream ends.
pub async fn follow_aerospace_events<R, F>(
    mut lines: tokio::io::Lines<R>,
    mut active_address: impl FnMut() -> F,
    changed: &tokio::sync::Notify,
    active: &tokio::sync::watch::Sender<Option<String>>,
) where
    R: tokio::io::AsyncBufRead + Unpin,
    F: std::future::Future<Output = Option<String>>,
{
    while let Ok(Some(_)) = lines.next_line().await {
        let address = active_address().await;
        active.send_if_modified(|old| {
            if *old == address {
                return false;
            }
            *old = address;
            true
        });
        changed.notify_one();
    }
}

#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "macos")]
mod macos {
    use super::{AEROSPACE_FORMAT, AeroWindow, parse_aerospace_focused, parse_aerospace_windows};
    use crate::sys::macos::AxWindow;
    use std::{
        io,
        path::PathBuf,
        time::{Duration, Instant},
    };

    const DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin"];
    const DETECT_FOR: Duration = Duration::from_secs(1);

    fn binary() -> Option<PathBuf> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .chain(DIRS.iter().map(PathBuf::from))
            .map(|dir| dir.join("aerospace"))
            .find(|bin| bin.is_file())
    }

    // Whether an AeroSpace server answers; without the binary nothing is spawned.
    pub fn aerospace_running() -> bool {
        let Some(bin) = binary() else {
            return false;
        };
        let child = std::process::Command::new(bin)
            .args(["list-workspaces", "--focused"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = child else {
            return false;
        };
        let deadline = Instant::now() + DETECT_FOR;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success(),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
            }
        }
    }

    async fn aerospace(args: &[&str]) -> io::Result<Vec<u8>> {
        let bin = binary().ok_or_else(|| io::Error::other("aerospace not found"))?;
        let mut cmd = tokio::process::Command::new(bin);
        cmd.args(args).stdin(std::process::Stdio::null());
        crate::terminal::output(cmd).await
    }

    pub async fn aerospace_windows() -> io::Result<Vec<AeroWindow>> {
        let out = aerospace(&[
            "list-windows",
            "--all",
            "--json",
            "--format",
            AEROSPACE_FORMAT,
        ])
        .await?;
        let json = serde_json::from_slice(&out).map_err(io::Error::other)?;
        Ok(parse_aerospace_windows(&json))
    }

    // An error when no window has focus, as AeroSpace reports it.
    pub async fn aerospace_focused() -> io::Result<Option<AeroWindow>> {
        let out = aerospace(&[
            "list-windows",
            "--focused",
            "--json",
            "--format",
            AEROSPACE_FORMAT,
        ])
        .await?;
        let json = serde_json::from_slice(&out).map_err(io::Error::other)?;
        Ok(parse_aerospace_focused(&json))
    }

    pub async fn aerospace_focus(id: u32) -> io::Result<()> {
        aerospace(&["focus", "--window-id", &id.to_string()]).await?;
        Ok(())
    }

    // Event lines until AeroSpace closes the stream; the child is killed on drop.
    pub fn aerospace_subscribe() -> io::Result<(
        tokio::process::Child,
        tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    )> {
        use tokio::io::AsyncBufReadExt;
        let bin = binary().ok_or_else(|| io::Error::other("aerospace not found"))?;
        let mut child = tokio::process::Command::new(bin)
            .args([
                "subscribe",
                "focus-changed",
                "focused-workspace-changed",
                "window-detected",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("no subscribe output"))?;
        Ok((child, tokio::io::BufReader::new(stdout).lines()))
    }

    // Terminal windows from AeroSpace's list, which has every workspace and needs no grant.
    pub async fn aerospace_terminal_windows() -> Option<Vec<crate::wm::Window>> {
        let listed = aerospace_windows().await.ok()?;
        let focused = aerospace_focused().await.ok().flatten().map(|w| w.id);
        tokio::task::spawn_blocking(move || {
            let frontmost = crate::sys::macos::frontmost_pid();
            crate::wm::terminal_windows(&crate::terminal::running_apps(), frontmost, |pid| {
                aerospace_ax_windows(&listed, pid, focused)
            })
        })
        .await
        .ok()
    }

    pub async fn aerospace_active_address() -> Option<String> {
        let window = aerospace_focused().await.ok().flatten()?;
        let pid = window.pid;
        let marks = tokio::task::spawn_blocking(move || crate::terminal::marks_windows(pid))
            .await
            .ok()?;
        if !marks {
            return Some(crate::wm::app_address(pid));
        }
        Some(crate::wm::focused_address(pid, Some(&window.title)))
    }

    // Whether AeroSpace focused the window; false leaves it to Accessibility.
    pub async fn aerospace_focus_address(address: &str) -> bool {
        let Ok(windows) = aerospace_windows().await else {
            return false;
        };
        let Some(id) = super::aerospace_window_for(&windows, address) else {
            return false;
        };
        if let Err(error) = aerospace_focus(id).await {
            eprintln!("switchboard: aerospace focus of {address} failed: {error}");
            return false;
        }
        true
    }

    // Events from `subscribe`; an AeroSpace without it is sampled like the plain desktop.
    pub async fn aerospace_watch(
        changed: std::sync::Arc<tokio::sync::Notify>,
        active: tokio::sync::watch::Sender<Option<String>>,
    ) {
        if let Ok((_child, lines)) = aerospace_subscribe() {
            super::follow_aerospace_events(lines, aerospace_active_address, &changed, &active)
                .await;
        }
        crate::wm::watch_frontmost(changed, active).await
    }

    // The windows of `pid` in the shape Accessibility lists them.
    pub fn aerospace_ax_windows(
        windows: &[AeroWindow],
        pid: i32,
        focused: Option<u32>,
    ) -> Vec<AxWindow> {
        windows
            .iter()
            .filter(|w| w.pid == pid)
            .map(|w| AxWindow {
                title: w.title.clone(),
                focused: focused == Some(w.id),
                main: false,
                id: None,
            })
            .collect()
    }
}
