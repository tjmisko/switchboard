//! Window managers. One `match` arm per backend.

use serde_json::Value;
use std::io;

#[cfg(all(target_os = "linux", feature = "attention"))]
pub mod context;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;

/// Placeholder for the window-manager event source. For now it parks forever
/// so the spawned task neither panics nor busy-loops while the real
/// implementation is built out.
pub async fn poll_window_manager(_tx: tokio::sync::mpsc::Sender<crate::model::events::Event>) {
    std::future::pending::<()>().await;
}

// Two polls in a row must agree, so a session restarting is not taken for a new desktop.
pub async fn desktop_changed<F>(started: Wm, mut detect: impl FnMut() -> F, every: std::time::Duration) -> String
where
    F: std::future::Future<Output = Option<Wm>>,
{
    let mut seen = None;
    let mut times = 0;
    loop {
        tokio::time::sleep(every).await;
        match detect().await.filter(|now| *now != started) {
            None => (seen, times) = (None, 0),
            Some(now) if Some(now) == seen => times += 1,
            Some(now) => (seen, times) = (Some(now), 1),
        }
        if let (Some(now), true) = (seen, times >= 2) {
            return format!("started under {started:?} but now see {now:?}; restart to use it");
        }
    }
}

/// Window: a top-level window as the desktop lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub address: String,
    pub pid: i32,
    pub class: String,
    pub title: String,
    pub tag: Option<String>,
    pub workspace: i64,
    pub at: (i64, i64),
    pub focused: bool,
}

pub fn app_address(pid: i32) -> String {
    format!("pid:{pid}")
}

pub fn parse_app_address(address: &str) -> Option<i32> {
    let digits = address.strip_prefix("pid:")?;
    if digits.is_empty() || digits.len() > 10 || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|pid| *pid > 0)
}

/// `ax:PID:MARKER`: the window of `pid` whose title ends with `MARKER`. A marker, not
/// the whole title, because titles change as an agent works and markers do not.
pub fn ax_address(pid: i32, marker: &str) -> String {
    format!("ax:{pid}:{marker}")
}

pub fn parse_ax_address(address: &str) -> Option<(i32, &str)> {
    let (digits, marker) = address.strip_prefix("ax:")?.split_once(':')?;
    let pid = parse_app_address(&format!("pid:{digits}"))?;
    (!marker.is_empty()).then_some((pid, marker))
}

/// Address of the focused window of a front-most terminal, from its title; app
/// level when the window is unmarked or unknown.
pub fn focused_address(pid: i32, title: Option<&str>) -> String {
    title
        .and_then(crate::route::Marker::trailing)
        .map_or_else(|| app_address(pid), |marker| ax_address(pid, &marker.to_string()))
}

/// Whether the front-most window `active` satisfies a focus aimed at `pending`. The
/// two may differ in granularity: an app-level address stands for any window of its
/// app, and an unmarked focused window can only be told apart at app level.
pub fn addresses_agree(pending: &str, active: &str) -> bool {
    if pending == active {
        return true;
    }
    let app_of = |address: &str| parse_app_address(address).or_else(|| parse_ax_address(address).map(|(pid, _)| pid));
    let one_app_level = parse_app_address(pending).is_some() != parse_app_address(active).is_some();
    one_app_level && app_of(pending).is_some() && app_of(pending) == app_of(active)
}

/// How a window came forward, which decides whether its app still needs activating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Raised {
    /// Raised within its app; the app is activated next.
    InPlace,
    /// Reached through the Window menu after activating the app, switching Spaces.
    /// Activating again could bring back the app's window on the old Space.
    ThroughMenu,
}

/// Raise a window Accessibility lists; one it does not list is on another Space, where
/// only its Window menu entry reaches it. The app is activated before the press,
/// because an inactive app does not reliably switch Spaces for its window.
pub fn raise_or_press(
    pid: i32,
    marker: &str,
    raise: impl Fn(i32, &str) -> io::Result<()>,
    activate: impl Fn(i32) -> io::Result<()>,
    press: impl Fn(i32, &str) -> io::Result<()>,
) -> io::Result<Raised> {
    match raise(pid, marker) {
        Ok(()) => Ok(Raised::InPlace),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            activate(pid)?;
            press(pid, marker)?;
            Ok(Raised::ThroughMenu)
        }
        Err(error) => Err(error),
    }
}

/// Raise the window, then activate the app, so the app's previous main window does
/// not flash in front. A raise that fails is logged, not fatal: the pane switch
/// and the activation still happened, and focus confirmation reports what landed.
pub fn focus_with(
    address: &str,
    activate: impl Fn(i32) -> io::Result<()>,
    raise: impl Fn(i32, &str) -> io::Result<Raised>,
) -> io::Result<()> {
    if let Some((pid, marker)) = parse_ax_address(address) {
        let raised = raise(pid, marker);
        if matches!(raised, Ok(Raised::ThroughMenu)) {
            return Ok(());
        }
        activate(pid)?;
        if let Err(error) = raised {
            eprintln!("switchboard: raising {address} failed, the app is in front: {error}");
        }
        return Ok(());
    }
    let pid = parse_app_address(address).ok_or_else(|| io::Error::other("invalid window address"))?;
    activate(pid)
}

const I3_SCRATCHPAD_WORKSPACE: i64 = -99;

#[derive(Default)]
pub struct Tiled {
    at: std::collections::HashMap<String, (i64, i64)>,
}

impl Tiled {
    pub fn freeze(&mut self, clients: &Value, windows: &mut [Window]) {
        let fullscreen: std::collections::HashSet<&str> = clients
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["fullscreen"].as_i64().is_some_and(|f| f != 0))
            .filter_map(|c| c["address"].as_str())
            .collect();
        self.at
            .retain(|address, _| windows.iter().any(|w| w.address == *address));
        for window in windows {
            if !fullscreen.contains(window.address.as_str()) {
                self.at.insert(window.address.clone(), window.at);
                continue;
            }
            if let Some(at) = self.at.get(&window.address) {
                window.at = *at;
            }
        }
    }
}

pub fn parse_hyprland_windows(clients: &Value) -> Vec<Window> {
    let mut out = Vec::new();
    for client in clients.as_array().into_iter().flatten() {
        let (Some(address), Some(pid)) = (
            client["address"].as_str(),
            client["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
        ) else {
            continue;
        };
        if client["mapped"] != true {
            continue;
        }
        let workspace = match (client["workspace"]["id"].as_i64(), client["at"][0].as_i64()) {
            (Some(workspace), Some(_)) if client["at"][1].as_i64().is_some() => workspace,
            _ => 0,
        };
        out.push(Window {
            address: address.into(),
            pid,
            class: client["class"].as_str().unwrap_or("").into(),
            title: client["title"].as_str().unwrap_or("").into(),
            tag: client["xdgTag"].as_str().map(String::from),
            workspace,
            at: (
                client["at"][0].as_i64().unwrap_or(0),
                client["at"][1].as_i64().unwrap_or(0),
            ),
            focused: client["focusHistoryID"] == 0,
        });
    }
    out
}

pub fn parse_i3_windows(tree: &Value) -> Vec<Window> {
    let mut out = Vec::new();
    collect_i3_windows(tree, 0, &mut out);
    out
}

fn collect_i3_windows(node: &Value, workspace: i64, out: &mut Vec<Window>) {
    let workspace = match node["type"].as_str() {
        Some("workspace") if node["name"] == "__i3_scratch" => I3_SCRATCHPAD_WORKSPACE,
        Some("workspace") => node["num"].as_i64().filter(|n| *n > 0).unwrap_or(0),
        _ => workspace,
    };
    let children: Vec<&Value> = ["nodes", "floating_nodes"]
        .into_iter()
        .flat_map(|key| node[key].as_array().into_iter().flatten())
        .collect();
    for child in &children {
        collect_i3_windows(child, workspace, out);
    }
    if !children.is_empty() || !matches!(node["type"].as_str(), Some("con" | "floating_con")) {
        return;
    }
    let (Some(id), true) = (
        node["id"].as_i64(),
        node["window"].is_number() || node["app_id"].is_string() || node["pid"].is_number(),
    ) else {
        return;
    };
    out.push(Window {
        address: id.to_string(),
        pid: node["pid"]
            .as_i64()
            .and_then(|p| i32::try_from(p).ok())
            .unwrap_or(0),
        class: node["app_id"]
            .as_str()
            .or_else(|| node["window_properties"]["class"].as_str())
            .unwrap_or("")
            .into(),
        title: node["name"].as_str().unwrap_or("").into(),
        tag: None,
        workspace,
        at: (
            node["rect"]["x"].as_i64().unwrap_or(0),
            node["rect"]["y"].as_i64().unwrap_or(0),
        ),
        focused: node["focused"] == true,
    });
}
