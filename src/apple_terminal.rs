//! Terminal.app, the terminal macOS ships. It has no CLI or socket and its window
//! titles carry no stable marker, so it is driven over AppleScript, keyed by the
//! tab's tty. Its AppleScript window id is the CGWindowID, and `index 1` is its front
//! window. Selecting a tab and moving its window to index 1 before activating the app
//! switches to the window's Space. The first request asks the user for the
//! Automation grant ("switchboard wants to control Terminal").

use crate::terminal::{Pane, PaneHandle, Terminal, WindowHint, tty_number};
use serde_json::Value;
use std::{io, time::Duration};

/// One bulk query costs about 330 ms (osascript start plus four Apple Events); a
/// per-tab loop costs several times that.
const LIST_TIMEOUT: Duration = Duration::from_millis(1500);
const FOCUS_TIMEOUT: Duration = Duration::from_millis(1000);

const LIST_SCRIPT: &str = "const w = Application('Terminal').windows; \
    JSON.stringify({id: w.id(), index: w.index(), tty: w.tabs.tty(), selected: w.tabs.selected()})";

const FOCUS_SCRIPT: &[&str] = &[
    "on run argv",
    "tell application \"Terminal\"",
    "set w to window id (item 1 of argv as integer)",
    "set selected of tab (item 2 of argv as integer) of w to true",
    "set index of w to 1",
    "activate",
    "end tell",
    "end run",
];

const CHECK_SCRIPT: &[&str] = &[
    "on run argv",
    "tell application \"Terminal\"",
    "set w to window id (item 1 of argv as integer)",
    "return (index of w is 1) and (selected of tab (item 2 of argv as integer) of w)",
    "end tell",
    "end run",
];

/// Pid of the user's running Terminal.app. Never launches it: an Apple Event to an
/// app that is not running would start it.
pub fn running() -> Option<i32> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    crate::sys::processes().into_iter().find(|stat| stat.comm == "Terminal").map(|stat| stat.pid)
}

async fn osascript(args: &[&str], timeout: Duration) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("/usr/bin/osascript");
    cmd.args(args).kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output()).await??;
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        return Err(io::Error::other(format!("osascript failed: {}", error.trim())));
    }
    Ok(out.stdout)
}

fn script_args<'a>(lines: &[&'a str], argv: &[&'a str]) -> Vec<&'a str> {
    lines.iter().flat_map(|line| ["-e", *line]).chain(argv.iter().copied()).collect()
}

/// The panes of Terminal.app `app`, from the bulk listing: one per tab. A tab is
/// focused when it is its window's selected tab and that window is Terminal's front
/// window; the route adds whether Terminal itself is the front-most app.
pub fn parse_panes(list: &Value, app: i32) -> Vec<Pane> {
    let column = |name: &str| list[name].as_array().cloned().unwrap_or_default();
    let (ids, indexes, ttys, selected) = (column("id"), column("index"), column("tty"), column("selected"));
    let mut out = Vec::new();
    for (w, id) in ids.iter().enumerate() {
        let Some(window) = id.as_u64() else {
            continue;
        };
        let front = indexes.get(w).and_then(Value::as_u64) == Some(1);
        let tabs = ttys.get(w).and_then(Value::as_array).cloned().unwrap_or_default();
        for (t, tty) in tabs.iter().enumerate() {
            let Some(tty) = tty.as_str().and_then(tty_number) else {
                continue;
            };
            let chosen = selected.get(w).and_then(|s| s.get(t)).and_then(Value::as_bool) == Some(true);
            out.push(Pane {
                tty,
                terminal: Terminal::AppleTerminal,
                handle: PaneHandle::AppleTerminal { app, window, tab: t as u64 + 1 },
                window: WindowHint::Pid(app),
                focused: front && chosen,
                tab: t as u64,
                col: 0,
                row: 0,
                title: String::new(),
            });
        }
    }
    out
}

pub async fn panes() -> io::Result<Vec<Pane>> {
    let Some(app) = running() else {
        return Ok(Vec::new());
    };
    let list = osascript(&["-l", "JavaScript", "-e", LIST_SCRIPT], LIST_TIMEOUT).await?;
    let list: Value = serde_json::from_slice(&list).map_err(io::Error::other)?;
    Ok(parse_panes(&list, app))
}

/// Select the tab, bring its window to the front of Terminal, and activate Terminal.
pub async fn focus(window: u64, tab: u64) -> io::Result<()> {
    let (window, tab) = (window.to_string(), tab.to_string());
    osascript(&script_args(FOCUS_SCRIPT, &[&window, &tab]), FOCUS_TIMEOUT).await?;
    Ok(())
}

/// Whether the tab is selected in Terminal's front window.
pub async fn is_selected(window: u64, tab: u64) -> io::Result<bool> {
    let (window, tab) = (window.to_string(), tab.to_string());
    let out = osascript(&script_args(CHECK_SCRIPT, &[&window, &tab]), FOCUS_TIMEOUT).await?;
    Ok(out.trim_ascii() == b"true")
}
