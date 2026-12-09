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
    name: "ghostty",
    process: "ghostty",
    window_classes: &["ghostty"],
    on_failure: OnFailure::KeepLastGood,
    raises_own_window: true,
};

const LIST_TIMEOUT: Duration = Duration::from_millis(1500);
const FOCUS_TIMEOUT: Duration = Duration::from_millis(1600);
const CHECK_TIMEOUT: Duration = Duration::from_millis(1000);
const UNSUPPORTED_BACKOFF: Duration = Duration::from_secs(600);

static GRANT: Grant = Grant::new("Ghostty");

// The terminal `tty` property arrived in Ghostty 1.4; before it the column is null.
const LIST_SCRIPT: &str = "(() => { const g = Application('com.mitchellh.ghostty'); \
    if (!g.running()) return '{}'; \
    const q = f => { try { return f(); } catch (e) { return null; } }; \
    return JSON.stringify({id: g.windows.tabs.terminals.id(), \
    tty: q(() => g.windows.tabs.terminals.tty()), \
    current: q(() => g.frontWindow.selectedTab.focusedTerminal.id())}); })()";

const FOCUS_SCRIPT: &[&str] = &[
    "on run argv",
    "if application id \"com.mitchellh.ghostty\" is not running then error \"Ghostty is not running\"",
    "tell application id \"com.mitchellh.ghostty\"",
    "set t to first terminal whose tty is (item 1 of argv)",
    "focus t",
    "activate",
    "end tell",
    "end run",
];

const CHECK_SCRIPT: &[&str] = &[
    "on run argv",
    "if application id \"com.mitchellh.ghostty\" is not running then return false",
    "tell application id \"com.mitchellh.ghostty\"",
    "return (tty of focused terminal of selected tab of front window) is (item 1 of argv)",
    "end tell",
    "end run",
];

pub fn running() -> Option<i32> {
    running_app("ghostty", "ghostty")
}

pub fn unsupported(list: &Value) -> bool {
    list.get("tty").is_some_and(Value::is_null)
}

pub fn parse_panes(list: &Value, app: i32) -> Vec<Pane> {
    nested_panes(list, app, Terminal::Ghostty, |tty| PaneHandle::Ghostty {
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
    if unsupported(&list) {
        let message = "Ghostty 1.4 or later is needed".to_string();
        GRANT.hold(
            Instant::now() + UNSUPPORTED_BACKOFF,
            io::ErrorKind::Unsupported,
            message.clone(),
        );
        return Err(io::Error::new(io::ErrorKind::Unsupported, message));
    }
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
