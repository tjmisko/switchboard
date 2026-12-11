//! macOS as a window manager: WezTerm and Terminal.app windows.

use super::{Window, app_address, ax_address, focus_with, focused_address, raise_or_press};
use crate::nav::focus::FocusStrategy;
use crate::sys::macos::{self as sys, AxWindow, WindowPlace};
use crate::{
    route::Marker,
    terminal::{AppWindows, TerminalApp},
};
use std::collections::HashMap;
use std::io;

/// Window server ids of marked windows, kept across listings: Accessibility lists only
/// the current Space, so a window on another Space keeps the id it had when last seen.
static WINDOW_IDS: std::sync::Mutex<Option<HashMap<Marker, u32>>> = std::sync::Mutex::new(None);

/// Desktop: the program that owns windows and keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wm {
    /// A window per marked Accessibility window of each terminal app, plus one app-level
    /// window per GUI (`pid:PID`) for what Accessibility cannot list or is not granted,
    /// and one app-level window for a terminal app that raises its own tabs.
    Accessibility,
    // The same windows, listed and focused through AeroSpace, which reaches its other workspaces.
    AeroSpace,
}

impl Wm {
    // Never spawns: both backends publish "macos". `probe` asks AeroSpace.
    pub fn detect() -> Option<Wm> {
        Some(Wm::Accessibility)
    }

    pub fn probe() -> Option<Wm> {
        if super::aerospace_running() {
            return Some(Wm::AeroSpace);
        }
        Some(Wm::Accessibility)
    }

    // The published name stays "macos".
    pub fn name(self) -> &'static str {
        "macos"
    }

    pub fn focus_strategy(self) -> FocusStrategy {
        FocusStrategy::AppLevel
    }

    /// Sample the front-most app quickly for a moment: a focus change is about to land.
    pub fn expect_focus_change(self) {
        *HOT_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(std::time::Instant::now() + HOT_FOR);
        HOT.notify_one();
    }

    /// Ask once per build for the Accessibility grant, and name the binary to grant.
    pub fn request_accessibility(self) {
        // Under `switchboard-launch` the grant belongs to the launcher, the responsible process.
        let exe = std::env::var_os("SWITCHBOARD_LAUNCHER")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_exe().ok());
        let stamp = exe.as_ref().map(|exe| {
            let modified = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
            let seconds = modified
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            format!("{} {seconds}", exe.display())
        });
        let marker = crate::config::state_dir().join("ax-prompted");
        let prompt = stamp
            .as_ref()
            .is_some_and(|stamp| std::fs::read_to_string(&marker).ok().as_ref() != Some(stamp));
        if prompt && let Some(stamp) = &stamp {
            let _ = std::fs::write(&marker, stamp);
        }
        if sys::ax_trusted(prompt) {
            eprintln!("switchboard: Accessibility granted, focus raises the exact terminal window");
            return;
        }
        let exe = exe.map_or_else(|| "switchboard".into(), |p| p.display().to_string());
        eprintln!(
            "switchboard: grant Accessibility to {exe} in System Settings > Privacy & Security > Accessibility \
             (Device Control and Data Access on macOS 27); \
             until then focus raises the whole app, not the window"
        );
    }

    pub fn frontmost_pid(self) -> Option<i32> {
        sys::frontmost_pid()
    }

    pub fn available(self) -> bool {
        true
    }

    // AeroSpace falls back to Accessibility for what it cannot answer.
    pub async fn windows(self) -> io::Result<Vec<Window>> {
        match self {
            Wm::AeroSpace => match super::aerospace_terminal_windows().await {
                Some(windows) => Ok(windows),
                None => ax_terminal_windows().await,
            },
            Wm::Accessibility => ax_terminal_windows().await,
        }
    }

    pub async fn active_address(self) -> io::Result<Option<String>> {
        match self {
            Wm::AeroSpace => match super::aerospace_active_address().await {
                Some(address) => Ok(Some(address)),
                None => ax_active_address().await,
            },
            Wm::Accessibility => ax_active_address().await,
        }
    }

    pub async fn focus(self, address: &str) -> io::Result<()> {
        match self {
            Wm::AeroSpace if super::aerospace_focus_address(address).await => Ok(()),
            Wm::AeroSpace | Wm::Accessibility => ax_focus(address).await,
        }
    }
}

async fn ax_terminal_windows() -> io::Result<Vec<Window>> {
    tokio::task::spawn_blocking(|| {
        let frontmost = sys::frontmost_pid();
        let mut ids = WINDOW_IDS.lock().unwrap_or_else(|e| e.into_inner());
        let ids = ids.get_or_insert_with(HashMap::new);
        let seen = std::cell::RefCell::new(Vec::new());
        let ax = |pid| {
            let listed = ax_windows_on_every_space(pid, frontmost == Some(pid));
            seen.borrow_mut().extend(listed.iter().cloned());
            listed
        };
        let mut windows = terminal_windows(&crate::terminal::running_apps(), frontmost, ax);
        remember_window_ids(ids, &seen.into_inner());
        place_windows(&mut windows, ids, sys::window_places);
        Ok(windows)
    })
    .await
    .map_err(io::Error::other)?
}

async fn ax_active_address() -> io::Result<Option<String>> {
    tokio::task::spawn_blocking(frontmost_address)
        .await
        .map_err(io::Error::other)
}

async fn ax_focus(address: &str) -> io::Result<()> {
    let address = address.to_owned();
    tokio::task::spawn_blocking(move || focus_macos(&address))
        .await
        .map_err(io::Error::other)?
}

pub async fn watch_layout(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
    desktop: tokio::sync::watch::Sender<Option<Wm>>,
) {
    let detect = || async { tokio::task::spawn_blocking(Wm::probe).await.ok().flatten() };
    loop {
        let Some(wm) = detect().await else {
            return;
        };
        desktop.send_replace(Some(wm));
        let watching = async {
            match wm {
                Wm::Accessibility => watch_frontmost(changed.clone(), active.clone()).await,
                Wm::AeroSpace => super::aerospace_watch(changed.clone(), active.clone()).await,
            }
        };
        tokio::select! {
            _ = watching => {}
            _ = super::desktop_changed(wm, detect, DETECT_EVERY) => {
                eprintln!("switchboard: the desktop changed from {wm:?}");
            }
        }
    }
}

const DETECT_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// How long after a dispatch the front-most app is sampled at the fast rate.
const HOT_FOR: std::time::Duration = std::time::Duration::from_secs(1);

static HOT_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
static HOT: std::sync::LazyLock<tokio::sync::Notify> = std::sync::LazyLock::new(Default::default);

fn hot() -> bool {
    HOT_UNTIL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|until| std::time::Instant::now() < until)
}

/// macOS has no focus events for a daemon without a run loop, so the front-most window is sampled.
pub(super) async fn watch_frontmost(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    let mut previous_read = std::time::Instant::now();
    loop {
        let wait = if hot() { 100 } else { 500 };
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(wait)) => {}
            _ = HOT.notified() => {}
        }
        let read = std::time::Instant::now();
        let Ok(address) = tokio::task::spawn_blocking(frontmost_address).await else {
            continue;
        };
        let since_unchanged = std::mem::replace(&mut previous_read, read);
        let dispatched = hot();
        let mut by_user = false;
        let modified = active.send_if_modified(|old| {
            if *old == address {
                return false;
            }
            by_user = crate::counters::user_focus_change(old, &address, dispatched);
            *old = address;
            true
        });
        if modified {
            changed.notify_one();
        }
        if by_user {
            crate::counters::FOCUS_WINDOW
                .arrived(Some(since_unchanged.elapsed().as_micros() as u64));
        }
    }
}

/// Window-menu titles whose marker no listed window carries, as unfocused windows: the
/// windows Accessibility cannot see because they are on another Space.
pub fn other_space_windows(listed: &[AxWindow], menu: Vec<String>) -> Vec<AxWindow> {
    let marker = |title: &str| Marker::trailing(title);
    let known: std::collections::HashSet<Marker> =
        listed.iter().filter_map(|w| marker(&w.title)).collect();
    let mut seen = std::collections::HashSet::new();
    menu.into_iter()
        .filter(|title| marker(title).is_some_and(|m| !known.contains(&m) && seen.insert(m)))
        .map(|title| AxWindow {
            title,
            focused: false,
            main: false,
            id: None,
        })
        .collect()
}

/// An app's Accessibility windows plus, from its Window menu, the marked ones on other
/// Spaces. Empty without the Accessibility grant.
fn ax_windows_on_every_space(pid: i32, front: bool) -> Vec<AxWindow> {
    let Ok(mut listed) = sys::ax_windows(pid, front) else {
        return Vec::new();
    };
    let menu = sys::ax_menu_window_titles(pid).unwrap_or_default();
    listed.extend(other_space_windows(&listed, menu));
    listed
}

/// Record the window id of each marked Accessibility window.
pub fn remember_window_ids(ids: &mut HashMap<Marker, u32>, listed: &[AxWindow]) {
    for window in listed {
        let (Some(id), Some(marker)) = (window.id, Marker::trailing(&window.title)) else {
            continue;
        };
        ids.insert(marker, id);
    }
}

/// Give each marked window its desktop number and position, so sessions sort by
/// desktop, then window, then tab as they do under a tiling window manager. A window
/// whose id is unknown, or that `locate` cannot place, keeps desktop 0 and no place.
/// Ids of windows that are gone are forgotten.
pub fn place_windows(
    windows: &mut [Window],
    ids: &mut HashMap<Marker, u32>,
    locate: impl FnOnce(&[u32]) -> HashMap<u32, WindowPlace>,
) {
    let marker_of = |window: &Window| {
        window
            .tag
            .as_deref()
            .and_then(Marker::parse)
            .filter(|m| m.window.is_some())
    };
    let present: std::collections::HashSet<Marker> = windows.iter().filter_map(marker_of).collect();
    ids.retain(|marker, _| present.contains(marker));
    let mut wanted: Vec<u32> = ids.values().copied().collect();
    wanted.sort_unstable();
    wanted.dedup();
    let placed = locate(&wanted);
    ids.retain(|_, id| placed.contains_key(id));
    for window in windows.iter_mut() {
        let Some(place) = marker_of(window)
            .and_then(|marker| ids.get(&marker))
            .and_then(|id| placed.get(id))
        else {
            continue;
        };
        window.workspace = place.desktop;
        window.at = place.at;
    }
}

/// Marker of the window that has the keyboard: the focused one, else the main one.
fn focused_marker(ax: &[AxWindow]) -> Option<Marker> {
    let window = ax
        .iter()
        .find(|w| w.focused)
        .or_else(|| ax.iter().find(|w| w.main))?;
    Marker::trailing(&window.title)
}

/// The front-most window: a terminal's focused window, else the front-most app.
/// Only terminals are asked over Accessibility; other apps are left alone.
fn frontmost_address() -> Option<String> {
    let pid = sys::frontmost_pid()?;
    if !crate::terminal::marks_windows(pid) {
        return Some(app_address(pid));
    }
    let title = sys::ax_focused_title(pid).ok().flatten();
    Some(focused_address(pid, title.as_deref()))
}

fn focus_macos(address: &str) -> io::Result<()> {
    focus_with(address, sys::activate_app, |pid, marker| {
        raise_or_press(
            pid,
            marker,
            sys::ax_raise,
            sys::activate_app,
            sys::ax_press_menu_window,
        )
    })
}

/// The one window standing for a terminal that focuses its own windows and tabs (over
/// AppleScript), so panes join it by pid and focus only activates the app.
pub fn scripted_app_window(pid: i32, class: &str, frontmost: Option<i32>) -> Window {
    Window {
        address: app_address(pid),
        pid,
        class: class.into(),
        title: String::new(),
        tag: None,
        workspace: 0,
        at: (0, 0),
        focused: frontmost == Some(pid),
    }
}

/// The windows of every running terminal app: one per marked window, plus an app-level fallback.
pub fn terminal_windows(
    apps: &[TerminalApp],
    frontmost: Option<i32>,
    ax: impl Fn(i32) -> Vec<AxWindow>,
) -> Vec<Window> {
    let mut out = Vec::new();
    for app in apps {
        let pid = app.pid;
        if app.windows == AppWindows::Scripted {
            out.push(scripted_app_window(pid, app.class, frontmost));
            continue;
        }
        let ax = ax(pid);
        let front = frontmost == Some(pid);
        let focused = if front { focused_marker(&ax) } else { None };
        let window = |address: String, title: &str, tag: &str, focused: bool| Window {
            address,
            pid,
            class: app.class.into(),
            title: title.into(),
            tag: Some(tag.into()),
            workspace: 0,
            at: (0, 0),
            focused,
        };
        for (marker, title) in ax
            .iter()
            .filter_map(|w| Marker::trailing(&w.title).map(|m| (m, &w.title)))
        {
            let tag = marker.to_string();
            out.push(window(
                ax_address(pid, &tag),
                title,
                &tag,
                focused == Some(marker),
            ));
        }
        let app_level = Marker {
            gui: Some(i64::from(pid)),
            window: None,
        };
        out.push(window(
            app_address(pid),
            "",
            &app_level.to_string(),
            front && focused.is_none(),
        ));
    }
    out
}
