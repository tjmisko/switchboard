use crate::terminal::{
    OnFailure, Pane, PaneHandle, Spec, Terminal,
    applescript::{Grant, nested_panes, osascript, running_app, script_args},
};
use serde_json::Value;
use std::{
    io,
    time::{Duration, Instant},
};

pub(crate) const SPEC: Spec = Spec {
    name: "iterm2",
    process: "iTerm2",
    window_classes: &["iterm2"],
    on_failure: OnFailure::KeepLastGood,
    raises_own_window: true,
};

const LIST_TIMEOUT: Duration = Duration::from_millis(1500);
const FOCUS_TIMEOUT: Duration = Duration::from_millis(1600);
const CHECK_TIMEOUT: Duration = Duration::from_millis(1000);

static GRANT: Grant = Grant::new("iTerm2");

const LIST_SCRIPT: &str = "(() => { const i = Application('com.googlecode.iterm2'); \
    if (!i.running()) return '{}'; \
    const q = f => { try { return f(); } catch (e) { return null; } }; \
    return JSON.stringify({id: i.windows.tabs.sessions.id(), \
    tty: i.windows.tabs.sessions.tty(), \
    current: q(() => i.currentWindow.currentSession.id())}); })()";

const FOCUS_SCRIPT: &[&str] = &[
    "on run argv",
    "if application id \"com.googlecode.iterm2\" is not running then error \"iTerm2 is not running\"",
    "tell application id \"com.googlecode.iterm2\"",
    "repeat with w in windows",
    "repeat with t in tabs of w",
    "set hits to (sessions of t whose tty is (item 1 of argv))",
    "if hits is not {} then",
    "select w",
    "select t",
    "select (item 1 of hits)",
    "activate",
    "return",
    "end if",
    "end repeat",
    "end repeat",
    "error \"no iTerm2 session has that tty\"",
    "end tell",
    "end run",
];

const CHECK_SCRIPT: &[&str] = &[
    "on run argv",
    "if application id \"com.googlecode.iterm2\" is not running then return false",
    "tell application id \"com.googlecode.iterm2\"",
    "return (tty of current session of current window) is (item 1 of argv)",
    "end tell",
    "end run",
];

pub fn running() -> Option<i32> {
    running_app("iTerm2", "iTerm2")
}

pub fn parse_panes(list: &Value, app: i32) -> Vec<Pane> {
    nested_panes(list, app, Terminal::ITerm2, |tty| PaneHandle::ITerm2 {
        tty: tty.into(),
    })
}

pub async fn panes() -> io::Result<Vec<Pane>> {
    let Some(app) = running() else {
        return Ok(Vec::new());
    };
    GRANT.check(Instant::now())?;
    let list = osascript(
        &GRANT,
        &["-l", "JavaScript", "-e", LIST_SCRIPT],
        LIST_TIMEOUT,
    )
    .await?;
    let list: Value = serde_json::from_slice(&list).map_err(io::Error::other)?;
    Ok(parse_panes(&list, app))
}

pub async fn focus(tty: &str) -> io::Result<()> {
    osascript(&GRANT, &script_args(FOCUS_SCRIPT, &[tty]), FOCUS_TIMEOUT).await?;
    Ok(())
}

pub async fn is_focused(tty: &str) -> io::Result<bool> {
    let out = osascript(&GRANT, &script_args(CHECK_SCRIPT, &[tty]), CHECK_TIMEOUT).await?;
    Ok(out.trim_ascii() == b"true")
}
