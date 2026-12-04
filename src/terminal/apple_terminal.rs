//! Terminal.app, the terminal macOS ships. It has no CLI or socket and its window
//! titles carry no stable marker, so it is driven over AppleScript, keyed by the
//! tab's tty. Its AppleScript window id is the CGWindowID, and `index 1` is its front
//! window. Selecting a tab and moving its window to index 1 before activating the app
//! switches to the window's Space. The first request asks the user for the
//! Automation grant ("switchboard wants to control Terminal").

use crate::{
    route::WindowHint,
    terminal::{OnFailure, Pane, PaneHandle, Spec, Terminal, tty_number},
};
use serde_json::Value;
use std::{io, time::Duration};

pub(crate) const SPEC: Spec = Spec {
    name: "appleterminal",
    process: "Terminal",
    window_classes: &["terminal"],
    on_failure: OnFailure::KeepLastGood,
    raises_own_window: true,
};

/// One bulk query costs about 330 ms (osascript start plus four Apple Events); a
/// per-tab loop costs several times that.
const LIST_TIMEOUT: Duration = Duration::from_millis(1500);
/// A focus may retry its raise for up to a second; the client gives up after two.
const FOCUS_TIMEOUT: Duration = Duration::from_millis(1600);
const CHECK_TIMEOUT: Duration = Duration::from_millis(1000);

// Every script checks that Terminal runs before addressing it: addressing an app that
// is not running launches it, and Terminal may quit after `running` looked.
const LIST_SCRIPT: &str = "const t = Application('Terminal'); const w = t.windows; \
    t.running() ? JSON.stringify({id: w.id(), index: w.index(), tty: w.tabs.tty(), selected: w.tabs.selected(), processes: w.tabs.processes()}) : '{}'";

/// argv: window id, tab tty. The tab is found by its tty, which cannot go stale the
/// way a tab's position does when tabs open, close or move.
const FOCUS_SCRIPT: &[&str] = &[
    "on run argv",
    "if application \"Terminal\" is not running then error \"Terminal is not running\"",
    "tell application \"Terminal\"",
    "set w to window id (item 1 of argv as integer)",
    "set t to first tab of w whose tty is (item 2 of argv)",
    "if miniaturized of w then set miniaturized of w to false",
    // Terminal ignores `index` until it is active, and while a Space switch it set off
    // is still under way; it is set again until it holds, for up to a second.
    "activate",
    "set selected of t to true",
    "repeat 10 times",
    "set index of w to 1",
    "if index of w is 1 then exit repeat",
    "delay 0.1",
    "end repeat",
    "end tell",
    "end run",
];

const CHECK_SCRIPT: &[&str] = &[
    "on run argv",
    "if application \"Terminal\" is not running then return false",
    "tell application \"Terminal\"",
    "set w to window id (item 1 of argv as integer)",
    "set t to first tab of w whose tty is (item 2 of argv)",
    "return (index of w is 1) and (selected of t) and not (miniaturized of w)",
    "end tell",
    "end run",
];

/// After the user denies the Automation grant, every request fails with this error;
/// asking again on every refresh would only spawn failing processes.
const NOT_AUTHORIZED: &str = "-1743";
const DENIED_BACKOFF: Duration = Duration::from_secs(60);

static DENIED_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Pid of the user's running Terminal.app. Never launches it: an Apple Event to an
/// app that is not running would start it.
pub fn running() -> Option<i32> {
    crate::sys::recent(crate::sys::RECENT)
        .iter()
        .filter(|stat| stat.comm == "Terminal")
        .find(|stat| {
            crate::sys::cmdline(stat.pid)
                .is_some_and(|argv| argv.first().is_some_and(|exe| is_terminal_app(exe)))
        })
        .map(|stat| stat.pid)
}

/// Whether an executable path is Terminal.app's, not merely a program named Terminal.
pub fn is_terminal_app(exe: &str) -> bool {
    exe.ends_with("/Terminal.app/Contents/MacOS/Terminal")
}

async fn osascript(args: &[&str], timeout: Duration) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("/usr/bin/osascript");
    cmd.args(args).kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output()).await??;
    if !out.status.success() {
        let error = String::from_utf8_lossy(&out.stderr);
        if error.contains(NOT_AUTHORIZED) {
            *DENIED_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) =
                Some(std::time::Instant::now() + DENIED_BACKOFF);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Automation of Terminal not granted",
            ));
        }
        return Err(io::Error::other(format!(
            "osascript failed: {}",
            error.trim()
        )));
    }
    Ok(out.stdout)
}

fn denied() -> bool {
    DENIED_UNTIL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|until| std::time::Instant::now() < until)
}

pub fn script_args<'a>(lines: &[&'a str], argv: &[&'a str]) -> Vec<&'a str> {
    lines
        .iter()
        .flat_map(|line| ["-e", *line])
        .chain(argv.iter().copied())
        .collect()
}

/// The panes of Terminal.app `app`, one per tab, from the bulk listing.
pub fn parse_panes(list: &Value, app: i32) -> Vec<Pane> {
    let column = |name: &str| list[name].as_array().cloned().unwrap_or_default();
    let (ids, indexes, ttys, selected) = (
        column("id"),
        column("index"),
        column("tty"),
        column("selected"),
    );
    let processes = column("processes");
    let mut out = Vec::new();
    for (w, id) in ids.iter().enumerate() {
        let Some(window) = id.as_u64() else {
            continue;
        };
        let front = indexes.get(w).and_then(Value::as_u64) == Some(1);
        let tabs = ttys
            .get(w)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for (t, tty) in tabs.iter().enumerate() {
            let Some((tty_path, tty)) = tty
                .as_str()
                .and_then(|path| Some((path, tty_number(path)?)))
            else {
                continue;
            };
            // A tab whose shell exited keeps its tty name after a new tab reuses the tty.
            let dead = processes
                .get(w)
                .and_then(|p| p.get(t))
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
            if dead {
                continue;
            }
            let chosen = selected
                .get(w)
                .and_then(|s| s.get(t))
                .and_then(Value::as_bool)
                == Some(true);
            out.push(Pane {
                tty,
                terminal: Terminal::AppleTerminal,
                handle: PaneHandle::AppleTerminal {
                    window,
                    tty: tty_path.into(),
                },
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
    if denied() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Automation of Terminal not granted",
        ));
    }
    let list = osascript(&["-l", "JavaScript", "-e", LIST_SCRIPT], LIST_TIMEOUT).await?;
    let list: Value = serde_json::from_slice(&list).map_err(io::Error::other)?;
    Ok(parse_panes(&list, app))
}

/// Select the tab with tty `tty`, bring its window to the front of Terminal (restored
/// when minimized), and activate Terminal.
pub async fn focus(window: u64, tty: &str) -> io::Result<()> {
    let window = window.to_string();
    osascript(&script_args(FOCUS_SCRIPT, &[&window, tty]), FOCUS_TIMEOUT).await?;
    Ok(())
}

/// Whether the tab with tty `tty` is selected in Terminal's front, unminimized window.
pub async fn is_selected(window: u64, tty: &str) -> io::Result<bool> {
    let window = window.to_string();
    let out = osascript(&script_args(CHECK_SCRIPT, &[&window, tty]), CHECK_TIMEOUT).await?;
    Ok(out.trim_ascii() == b"true")
}
