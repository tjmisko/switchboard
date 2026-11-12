use super::{Window, app_address, ax_address, focus_with, focused_address, raise_or_press};
use crate::route::Marker;
use crate::sys::macos::{self as sys, AxWindow};
use std::io;

/// Desktop: the program that owns windows and keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wm {
    /// A window per marked Accessibility window of each WezTerm GUI, plus one app-level
    /// window per GUI (`pid:PID`) for what Accessibility cannot list or is not granted,
    /// and one app-level window for Terminal.app, which raises its own tabs.
    MacOS,
}

impl Wm {
    pub fn detect() -> Option<Wm> {
        Some(Wm::MacOS)
    }

    pub fn reports_focus(self) -> bool {
        true
    }

    /// Some windows stand for whole applications, which changes how navigation works:
    /// panes join a window by GUI pid as well as by title tag, each pane is activated
    /// before its app so the app comes up showing it, a focus is confirmed by
    /// `nav::verify` (front-most app and every pane active) rather than by address,
    /// and an app-level route of a multi-window GUI also asks the WezTerm integration
    /// to raise the window (`SWITCHBOARD_FOCUS`).
    pub fn app_granular(self) -> bool {
        true
    }

    /// Sample the front-most app quickly for a moment: a focus change is about to land.
    pub fn expect_focus_change(self) {
        *HOT_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + HOT_FOR);
        HOT.notify_one();
    }

    /// Ask for the Accessibility grant that lets navigation raise the exact window, and
    /// say which binary to grant when it is missing. macOS shows its dialog once per
    /// binary path and build (a marker in the state dir); later starts only check.
    pub fn request_accessibility(self) {
        // Under `switchboard-launch` the grant belongs to the launcher, the responsible process.
        let exe = std::env::var_os("SWITCHBOARD_LAUNCHER")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::current_exe().ok());
        let stamp = exe.as_ref().map(|exe| {
            let modified = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
            let seconds = modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            format!("{} {seconds}", exe.display())
        });
        let marker = crate::config::state_dir().join("ax-prompted");
        let prompt = stamp.as_ref().is_some_and(|stamp| std::fs::read_to_string(&marker).ok().as_ref() != Some(stamp));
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

    pub async fn windows(self) -> io::Result<Vec<Window>> {
        tokio::task::spawn_blocking(|| {
            let dir = crate::terminal::wezterm_socket_dir().ok_or_else(|| io::Error::other("no wezterm socket dir"))?;
            let frontmost = sys::frontmost_pid();
            let ax = |pid| ax_windows_on_every_space(pid, frontmost == Some(pid));
            let mut windows = wezterm_gui_windows(&dir, frontmost, is_ax_terminal, ax);
            windows.extend(crate::apple_terminal::running().map(|pid| scripted_app_window(pid, frontmost)));
            Ok(windows)
        })
        .await
        .map_err(io::Error::other)?
    }

    pub async fn active_address(self) -> io::Result<Option<String>> {
        tokio::task::spawn_blocking(frontmost_address)
            .await
            .map_err(io::Error::other)
    }

    pub async fn focus(self, address: &str) -> io::Result<()> {
        let address = address.to_owned();
        tokio::task::spawn_blocking(move || focus_macos(&address))
            .await
            .map_err(io::Error::other)?
    }
}

pub async fn watch_layout(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    watch_frontmost(changed, active).await
}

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

/// macOS has no focus event stream a daemon without a run loop can hear, so the
/// front-most application and, for a terminal, its focused window are sampled: every
/// 100 ms while a focus change is expected, every 500 ms otherwise. A sample is one
/// window-list read, plus two Accessibility requests when a terminal is in front.
async fn watch_frontmost(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    loop {
        let wait = if hot() { 100 } else { 500 };
        tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(wait)) => {}
            _ = HOT.notified() => {}
        }
        let Ok(address) = tokio::task::spawn_blocking(frontmost_address).await else {
            continue;
        };
        let modified = active.send_if_modified(|old| {
            if *old == address {
                return false;
            }
            *old = address;
            true
        });
        if modified {
            changed.notify_one();
        }
    }
}

/// Executable-name prefixes of the terminals whose windows are listed and raised through
/// Accessibility. The seam for another terminal: add its name here and have its pane
/// parser put the stable `[sbw:..]` title marker in each pane's `WindowHint::Tag`.
const AX_TERMINALS: &[&str] = &["wezterm-gui"];

pub fn is_ax_terminal(pid: i32) -> bool {
    sys::stat(pid)
        .is_ok_and(|stat| stat.is_some_and(|stat| AX_TERMINALS.iter().any(|name| stat.comm.starts_with(name))))
}

/// Window-menu titles whose marker no listed window carries, as unfocused windows: the
/// windows Accessibility cannot see because they are on another Space.
pub fn other_space_windows(listed: &[AxWindow], menu: Vec<String>) -> Vec<AxWindow> {
    let marker = |title: &str| Marker::trailing(title);
    let known: std::collections::HashSet<Marker> = listed.iter().filter_map(|w| marker(&w.title)).collect();
    let mut seen = std::collections::HashSet::new();
    menu.into_iter()
        .filter(|title| marker(title).is_some_and(|m| !known.contains(&m) && seen.insert(m)))
        .map(|title| AxWindow { title, focused: false, main: false })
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

/// Marker of the window that has the keyboard: the focused one, else the main one.
fn focused_marker(ax: &[AxWindow]) -> Option<Marker> {
    let window = ax.iter().find(|w| w.focused).or_else(|| ax.iter().find(|w| w.main))?;
    Marker::trailing(&window.title)
}

/// The front-most window: a terminal's focused window, else the front-most app.
/// Only terminals are asked over Accessibility; other apps are left alone.
fn frontmost_address() -> Option<String> {
    let pid = sys::frontmost_pid()?;
    if !is_ax_terminal(pid) {
        return Some(app_address(pid));
    }
    let title = sys::ax_focused_title(pid).ok().flatten();
    Some(focused_address(pid, title.as_deref()))
}

fn focus_macos(address: &str) -> io::Result<()> {
    focus_with(address, sys::activate_app, |pid, marker| {
        raise_or_press(pid, marker, sys::ax_raise, sys::activate_app, sys::ax_press_menu_window)
    })
}

/// The one window standing for a terminal that focuses its own windows and tabs (over
/// AppleScript), so panes join it by pid and focus only activates the app.
pub fn scripted_app_window(pid: i32, frontmost: Option<i32>) -> Window {
    Window {
        address: app_address(pid),
        pid,
        class: "terminal".into(),
        title: String::new(),
        tag: None,
        workspace: 0,
        at: (0, 0),
        focused: frontmost == Some(pid),
    }
}

/// The windows of every WezTerm GUI that has a socket in `dir` and a live process: one
/// per marked window `ax` lists for it, plus an app-level window `[sbw:GUI:*]` as the
/// fallback for panes whose window Accessibility does not list (another Space, no
/// grant, no marker); `nav::resolve` prefers an exact window to it.
pub fn wezterm_gui_windows(
    dir: &std::path::Path,
    frontmost: Option<i32>,
    alive: impl Fn(i32) -> bool,
    ax: impl Fn(i32) -> Vec<AxWindow>,
) -> Vec<Window> {
    let mut pids: Vec<i32> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.strip_prefix("gui-sock-")?.parse().ok())
        .filter(|pid| *pid > 0 && alive(*pid))
        .collect();
    pids.sort_unstable();
    let mut out = Vec::new();
    for pid in pids {
        let ax = ax(pid);
        let front = frontmost == Some(pid);
        let focused = if front { focused_marker(&ax) } else { None };
        let window = |address: String, title: &str, tag: &str, focused: bool| Window {
            address,
            pid,
            class: "wezterm".into(),
            title: title.into(),
            tag: Some(tag.into()),
            workspace: 0,
            at: (0, 0),
            focused,
        };
        for (marker, title) in ax.iter().filter_map(|w| Marker::trailing(&w.title).map(|m| (m, &w.title))) {
            let tag = marker.to_string();
            out.push(window(ax_address(pid, &tag), title, &tag, focused == Some(marker)));
        }
        let app = Marker { gui: Some(i64::from(pid)), window: None };
        out.push(window(app_address(pid), "", &app.to_string(), front && focused.is_none()));
    }
    out
}
