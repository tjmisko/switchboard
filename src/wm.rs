use crate::sys::AxWindow;
use serde_json::Value;
use std::io;

/// Placeholder for the window-manager event source. For now it parks forever
/// so the spawned task neither panics nor busy-loops while the real
/// implementation is built out.
pub async fn poll_window_manager(_tx: tokio::sync::mpsc::Sender<crate::events::Event>) {
    std::future::pending::<()>().await;
}

const SESSION_VARS: [&str; 4] = ["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "I3SOCK", "DISPLAY"];
const SESSION_POLL: std::time::Duration = std::time::Duration::from_secs(5);

static SESSION: std::sync::RwLock<Vec<(String, std::ffi::OsString)>> =
    std::sync::RwLock::new(Vec::new());

pub fn session_var(name: &str) -> Option<std::ffi::OsString> {
    if let Some(value) = std::env::var_os(name).filter(|v| !v.is_empty()) {
        return Some(value);
    }
    let session = SESSION.read().unwrap_or_else(|e| e.into_inner());
    session
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

pub fn parse_session_environment(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, value)| SESSION_VARS.contains(key) && !value.is_empty())
        .map(|(key, value)| (key.into(), value.into()))
        .collect()
}

async fn import_session_environment() {
    let Ok(output) = tokio::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let found = parse_session_environment(&String::from_utf8_lossy(&output.stdout));
    let mut session = SESSION.write().unwrap_or_else(|e| e.into_inner());
    *session = found.into_iter().map(|(k, v)| (k, v.into())).collect();
}

pub async fn watch_layout(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    while Wm::detect() == Wm::None {
        import_session_environment().await;
        if Wm::detect() != Wm::None {
            break;
        }
        tokio::time::sleep(SESSION_POLL).await;
    }
    match Wm::detect() {
        Wm::I3 => watch_i3(changed).await,
        Wm::X11 => crate::x11::watch_layout(changed, active).await,
        Wm::MacOS => watch_frontmost(changed, active).await,
        Wm::Hyprland | Wm::None => watch_hyprland(changed, active).await,
    }
}

/// How long after a dispatch the front-most app is sampled at the fast rate.
const HOT_FOR: std::time::Duration = std::time::Duration::from_secs(1);

static HOT_UNTIL: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
static HOT: std::sync::LazyLock<tokio::sync::Notify> = std::sync::LazyLock::new(Default::default);

/// Sample the front-most app quickly for a moment: a focus change is about to land.
pub fn expect_focus_change() {
    *HOT_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + HOT_FOR);
    HOT.notify_one();
}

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

async fn watch_hyprland(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    use tokio::io::AsyncBufReadExt;
    loop {
        if let Some(path) = event_socket()
            && let Ok(stream) = tokio::net::UnixStream::connect(path).await
        {
            let mut lines = tokio::io::BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let (name, payload) = line.split_once(">>").unwrap_or((line.as_str(), ""));
                if name == "activewindowv2" {
                    active.send_replace(event_address(payload));
                    continue;
                }
                if matches!(
                    name,
                    "openwindow"
                        | "closewindow"
                        | "movewindow"
                        | "movewindowv2"
                        | "changefloatingmode"
                        | "moveworkspace"
                        | "moveworkspacev2"
                        | "renameworkspace"
                ) {
                    changed.notify_one();
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

pub fn event_address(payload: &str) -> Option<String> {
    let payload = payload.trim();
    if payload.is_empty() {
        return None;
    }
    if payload.starts_with("0x") {
        return Some(payload.into());
    }
    Some(format!("0x{payload}"))
}

pub fn hyprland_instance() -> Option<std::path::PathBuf> {
    let hypr = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("hypr");
    if let Some(signature) = session_var("HYPRLAND_INSTANCE_SIGNATURE") {
        let dir = hypr.join(signature);
        if dir.join(".socket.sock").exists() {
            return Some(dir);
        }
    }
    let mut live: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(hypr)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let lock = std::fs::read_to_string(dir.join("hyprland.lock")).ok()?;
            let pid: i32 = lock.lines().next()?.trim().parse().ok()?;
            let alive = crate::sys::stat(pid).is_ok_and(|stat| stat.is_some());
            if !alive || !dir.join(".socket.sock").exists() {
                return None;
            }
            Some((entry.metadata().and_then(|m| m.modified()).ok()?, dir))
        })
        .collect();
    live.sort();
    live.pop().map(|(_, dir)| dir)
}

fn event_socket() -> Option<std::path::PathBuf> {
    Some(hyprland_instance()?.join(".socket2.sock"))
}

pub async fn hyprland_request(request: &str) -> io::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let path = hyprland_instance()
        .ok_or_else(|| io::Error::other("no hyprland instance"))?
        .join(".socket.sock");
    let exchange = async {
        let mut stream = tokio::net::UnixStream::connect(path).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await?;
        Ok(reply)
    };
    tokio::time::timeout(std::time::Duration::from_millis(750), exchange).await?
}

/// Desktop: the program that owns windows and keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wm {
    Hyprland,
    X11,
    I3,
    /// A window per marked Accessibility window of each WezTerm GUI, plus one app-level
    /// window per GUI (`pid:PID`) for what Accessibility cannot list or is not granted,
    /// and one app-level window for Terminal.app, which raises its own tabs.
    MacOS,
    None,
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

impl Wm {
    pub fn detect() -> Wm {
        if session_var("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            return Wm::Hyprland;
        }
        if i3_socket().is_some() {
            return Wm::I3;
        }
        if hyprland_instance().is_some() {
            return Wm::Hyprland;
        }
        if cfg!(target_os = "macos") {
            return Wm::MacOS;
        }
        if session_var("DISPLAY").is_some() {
            return Wm::X11;
        }
        Wm::None
    }

    pub fn reports_focus(self) -> bool {
        matches!(self, Wm::Hyprland | Wm::MacOS)
    }

    /// Some windows stand for whole applications, which changes how navigation works:
    /// panes join a window by GUI pid as well as by title tag, each pane is activated
    /// before its app so the app comes up showing it, a focus is confirmed by
    /// `nav::verify` (front-most app and every pane active) rather than by address,
    /// and an app-level route of a multi-window GUI also asks the WezTerm integration
    /// to raise the window (`SWITCHBOARD_FOCUS`).
    pub fn app_granular(self) -> bool {
        self == Wm::MacOS
    }

    pub fn available(self) -> bool {
        match self {
            Wm::Hyprland => event_socket().is_some_and(|path| path.exists()),
            Wm::X11 => crate::x11::available(),
            Wm::I3 => i3_socket().is_some_and(|path| path.exists()),
            Wm::MacOS | Wm::None => true,
        }
    }

    pub async fn windows(self) -> io::Result<Vec<Window>> {
        match self {
            Wm::Hyprland => {
                let clients = hyprland_request("j/clients").await?;
                let clients = serde_json::from_slice(&clients).map_err(io::Error::other)?;
                let mut windows = parse_hyprland_windows(&clients);
                TILED
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .freeze(&clients, &mut windows);
                Ok(windows)
            }
            Wm::X11 => crate::x11::windows().await,
            Wm::I3 => Ok(parse_i3_windows(&i3_tree().await?)),
            Wm::MacOS => tokio::task::spawn_blocking(|| {
                let dir = crate::terminal::wezterm_socket_dir().ok_or_else(|| io::Error::other("no wezterm socket dir"))?;
                let frontmost = crate::sys::frontmost_pid();
                let ax = |pid| ax_windows_on_every_space(pid, frontmost == Some(pid));
                let mut windows = wezterm_gui_windows(&dir, frontmost, is_ax_terminal, ax);
                windows.extend(crate::apple_terminal::running().map(|pid| scripted_app_window(pid, frontmost)));
                Ok(windows)
            })
            .await
            .map_err(io::Error::other)?,
            Wm::None => Ok(Vec::new()),
        }
    }

    pub async fn active_address(self) -> io::Result<Option<String>> {
        match self {
            Wm::Hyprland => {
                let window: Value =
                    serde_json::from_slice(&hyprland_request("j/activewindow").await?)
                        .map_err(io::Error::other)?;
                Ok(window["address"].as_str().map(String::from))
            }
            Wm::X11 => crate::x11::active_address().await,
            Wm::I3 => Ok(parse_i3_windows(&i3_tree().await?)
                .into_iter()
                .find(|w| w.focused)
                .map(|w| w.address)),
            Wm::MacOS => tokio::task::spawn_blocking(frontmost_address)
                .await
                .map_err(io::Error::other),
            Wm::None => Ok(None),
        }
    }

    pub async fn focus(self, address: &str) -> io::Result<()> {
        match self {
            Wm::Hyprland => focus_hyprland(address).await,
            Wm::X11 => crate::x11::focus(address).await,
            Wm::I3 => focus_i3(address).await,
            Wm::MacOS => {
                let address = address.to_owned();
                tokio::task::spawn_blocking(move || focus_macos(&address))
                    .await
                    .map_err(io::Error::other)?
            }
            Wm::None => Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported")),
        }
    }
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

/// Executable-name prefixes of the terminals whose windows are listed and raised through
/// Accessibility. The seam for another terminal: add its name here and have its pane
/// parser put the stable `[sbw:..]` title marker in each pane's `WindowHint::Tag`.
const AX_TERMINALS: &[&str] = &["wezterm-gui"];

pub fn is_ax_terminal(pid: i32) -> bool {
    crate::sys::stat(pid)
        .is_ok_and(|stat| stat.is_some_and(|stat| AX_TERMINALS.iter().any(|name| stat.comm.starts_with(name))))
}

/// Ask for the Accessibility grant that lets navigation raise the exact window, and
/// say which binary to grant when it is missing. macOS shows its dialog once per
/// binary path and build (a marker in the state dir); later starts only check.
pub fn request_accessibility() {
    if !Wm::detect().app_granular() {
        return;
    }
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
    if crate::sys::ax_trusted(prompt) {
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

/// The trailing `[sbw:GUI:WINDOW]` of a window title, if it has one.
pub fn title_marker(title: &str) -> Option<&str> {
    let title = title.trim_end();
    let marker = &title[title.rfind("[sbw:")?..];
    let (gui, window) = marker.strip_prefix("[sbw:")?.strip_suffix(']')?.split_once(':')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
    (digits(gui) && digits(window)).then_some(marker)
}

/// Window-menu titles whose marker no listed window carries, as unfocused windows: the
/// windows Accessibility cannot see because they are on another Space.
pub fn other_space_windows(listed: &[AxWindow], menu: Vec<String>) -> Vec<AxWindow> {
    let marker = |title: &str| title_marker(title).map(str::to_owned);
    let known: std::collections::HashSet<String> = listed.iter().filter_map(|w| marker(&w.title)).collect();
    let mut seen = std::collections::HashSet::new();
    menu.into_iter()
        .filter(|title| marker(title).is_some_and(|m| !known.contains(&m) && seen.insert(m)))
        .map(|title| AxWindow { title, focused: false, main: false })
        .collect()
}

/// An app's Accessibility windows plus, from its Window menu, the marked ones on other
/// Spaces. Empty without the Accessibility grant.
fn ax_windows_on_every_space(pid: i32, front: bool) -> Vec<AxWindow> {
    let Ok(mut listed) = crate::sys::ax_windows(pid, front) else {
        return Vec::new();
    };
    let menu = crate::sys::ax_menu_window_titles(pid).unwrap_or_default();
    listed.extend(other_space_windows(&listed, menu));
    listed
}

/// Marker of the window that has the keyboard: the focused one, else the main one.
fn focused_marker(ax: &[AxWindow]) -> Option<&str> {
    let window = ax.iter().find(|w| w.focused).or_else(|| ax.iter().find(|w| w.main))?;
    title_marker(&window.title)
}

/// Address of the focused window of a front-most terminal, from its title; app
/// level when the window is unmarked or unknown.
pub fn focused_address(pid: i32, title: Option<&str>) -> String {
    title
        .and_then(title_marker)
        .map_or_else(|| app_address(pid), |marker| ax_address(pid, marker))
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

/// The front-most window: a terminal's focused window, else the front-most app.
/// Only terminals are asked over Accessibility; other apps are left alone.
fn frontmost_address() -> Option<String> {
    let pid = crate::sys::frontmost_pid()?;
    if !is_ax_terminal(pid) {
        return Some(app_address(pid));
    }
    let title = crate::sys::ax_focused_title(pid).ok().flatten();
    Some(focused_address(pid, title.as_deref()))
}

fn focus_macos(address: &str) -> io::Result<()> {
    focus_with(address, crate::sys::activate_app, |pid, marker| {
        raise_or_press(pid, marker, crate::sys::ax_raise, crate::sys::activate_app, crate::sys::ax_press_menu_window)
    })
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
        for marker in ax.iter().filter_map(|w| title_marker(&w.title).map(|m| (m, &w.title))) {
            out.push(window(ax_address(pid, marker.0), marker.1, marker.0, focused == Some(marker.0)));
        }
        out.push(window(app_address(pid), "", &format!("[sbw:{pid}:*]"), front && focused.is_none()));
    }
    out
}

static TILED: std::sync::LazyLock<std::sync::Mutex<Tiled>> =
    std::sync::LazyLock::new(Default::default);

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

async fn focus_hyprland(address: &str) -> std::io::Result<()> {
    let valid = address.strip_prefix("0x").is_some_and(|s| {
        !s.is_empty() && s.len() <= 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
    });
    if !valid {
        return Err(std::io::Error::other("invalid window address"));
    }
    let lua = format!("eval hl.dispatch(hl.dsp.focus({{ window = \"address:{address}\" }}))");
    if hyprland_request(&lua).await?.trim_ascii() == b"ok" {
        return Ok(());
    }
    let legacy = hyprland_request(&format!("dispatch focuswindow address:{address}")).await?;
    if legacy.trim_ascii() == b"ok" {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "hyprland focus failed: {}",
        String::from_utf8_lossy(&legacy).trim()
    )))
}

const I3_MAGIC: &[u8; 6] = b"i3-ipc";
const I3_RUN_COMMAND: u32 = 0;
const I3_SUBSCRIBE: u32 = 2;
const I3_GET_TREE: u32 = 4;
const I3_MAX_REPLY: usize = 16 << 20;
const I3_SCRATCHPAD_WORKSPACE: i64 = -99;

fn i3_socket() -> Option<std::path::PathBuf> {
    ["SWAYSOCK", "I3SOCK"]
        .into_iter()
        .find_map(session_var)
        .map(std::path::PathBuf::from)
}

fn i3_frame(kind: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + payload.len());
    out.extend_from_slice(I3_MAGIC);
    out.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(payload);
    out
}

async fn i3_read_frame<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> io::Result<(u32, Vec<u8>)> {
    use tokio::io::AsyncReadExt;
    let mut header = [0u8; 14];
    reader.read_exact(&mut header).await?;
    if &header[..6] != I3_MAGIC {
        return Err(io::Error::other("bad i3 ipc magic"));
    }
    let len = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
    let kind = u32::from_ne_bytes(header[10..14].try_into().unwrap());
    if len > I3_MAX_REPLY {
        return Err(io::Error::other("i3 ipc reply too large"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok((kind, payload))
}

async fn i3_request(kind: u32, payload: &[u8]) -> io::Result<Vec<u8>> {
    use tokio::io::AsyncWriteExt;
    let path = i3_socket().ok_or_else(|| io::Error::other("no i3 socket"))?;
    let exchange = async {
        let mut stream = tokio::net::UnixStream::connect(path).await?;
        stream.write_all(&i3_frame(kind, payload)).await?;
        let (_, reply) = i3_read_frame(&mut stream).await?;
        Ok(reply)
    };
    tokio::time::timeout(std::time::Duration::from_millis(750), exchange).await?
}

async fn i3_tree() -> io::Result<Value> {
    let reply = i3_request(I3_GET_TREE, b"").await?;
    serde_json::from_slice(&reply).map_err(io::Error::other)
}

async fn focus_i3(address: &str) -> io::Result<()> {
    let valid =
        !address.is_empty() && address.len() <= 20 && address.bytes().all(|c| c.is_ascii_digit());
    if !valid {
        return Err(io::Error::other("invalid window address"));
    }
    let reply = i3_request(
        I3_RUN_COMMAND,
        format!("[con_id={address}] focus").as_bytes(),
    )
    .await?;
    let results: Value = serde_json::from_slice(&reply).map_err(io::Error::other)?;
    if results
        .as_array()
        .is_some_and(|r| !r.is_empty() && r.iter().all(|r| r["success"] == true))
    {
        return Ok(());
    }
    Err(io::Error::other("i3 focus failed"))
}

async fn watch_i3(changed: std::sync::Arc<tokio::sync::Notify>) {
    use tokio::io::AsyncWriteExt;
    loop {
        if let Some(path) = i3_socket()
            && let Ok(mut stream) = tokio::net::UnixStream::connect(path).await
            && stream
                .write_all(&i3_frame(I3_SUBSCRIBE, br#"["window","workspace"]"#))
                .await
                .is_ok()
        {
            while let Ok((kind, _)) = i3_read_frame(&mut stream).await {
                // Events carry the high bit; the subscribe reply does not.
                if kind & 0x8000_0000 != 0 {
                    changed.notify_one();
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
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
