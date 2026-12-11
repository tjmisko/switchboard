//! Window managers. One `match` arm per backend.

#[cfg(target_os = "linux")]
use serde_json::Value;
use {crate::nav::focus::FocusStrategy, std::io};

#[cfg(target_os = "macos")]
mod accessibility;
mod aerospace;
mod ax;
#[cfg(target_os = "linux")]
pub mod gnome;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod hyprland;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod i3;
#[cfg(target_os = "linux")]
mod kwin;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod niri;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod session;
#[cfg(windows)]
mod win32;
#[cfg(target_os = "linux")]
pub mod x11;

#[cfg(target_os = "macos")]
pub use accessibility::*;
pub use aerospace::*;
pub use ax::*;
#[cfg(windows)]
pub use win32::*;
#[cfg(target_os = "linux")]
pub use {hyprland::*, i3::*, kwin::*, niri::*, session::*};
#[cfg(not(target_os = "linux"))]
pub use {
    hyprland::{Tiled, parse_hyprland_windows},
    i3::parse_i3_windows,
    niri::{NiriEvents, NiriUpdate, parse_niri_windows},
};

/// Placeholder for the window-manager event source. For now it parks forever
/// so the spawned task neither panics nor busy-loops while the real
/// implementation is built out.
pub async fn poll_window_manager(_tx: tokio::sync::mpsc::Sender<crate::model::events::Event>) {
    std::future::pending::<()>().await;
}

// Two polls in a row must agree, so a session restarting is not taken for a new desktop.
pub async fn desktop_changed<F>(
    started: Wm,
    mut detect: impl FnMut() -> F,
    every: std::time::Duration,
) -> String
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

// What navigation asks of a desktop, so tests can stand in a fake.
pub trait Desktop: Copy {
    fn strategy(self) -> FocusStrategy;
    fn windows(self) -> impl Future<Output = io::Result<Vec<Window>>> + Send;
    fn active(self) -> impl Future<Output = io::Result<Option<String>>> + Send;
    fn focus(self, address: &str) -> impl Future<Output = io::Result<()>> + Send;
}

impl Desktop for Wm {
    fn strategy(self) -> FocusStrategy {
        self.focus_strategy()
    }

    fn windows(self) -> impl Future<Output = io::Result<Vec<Window>>> + Send {
        Wm::windows(self)
    }

    fn active(self) -> impl Future<Output = io::Result<Option<String>>> + Send {
        self.active_address()
    }

    fn focus(self, address: &str) -> impl Future<Output = io::Result<()>> + Send {
        Wm::focus(self, address)
    }
}

#[cfg(target_os = "linux")]
pub async fn watch_layout(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
    desktop: tokio::sync::watch::Sender<Option<Wm>>,
) {
    let wm = loop {
        if let Some(wm) = Wm::detect() {
            break wm;
        }
        import_session_environment().await;
        if let Some(wm) = Wm::detect() {
            break wm;
        }
        tokio::time::sleep(SESSION_POLL).await;
    };
    desktop.send_replace(Some(wm));
    let watching = async {
        match wm {
            Wm::I3 => watch_i3(changed).await,
            Wm::X11 => x11::watch_layout(changed, active).await,
            Wm::Hyprland => watch_hyprland(changed, active).await,
            Wm::Niri => watch_niri(changed, active).await,
            Wm::Kwin => watch_kwin(changed, active).await,
            Wm::Gnome => gnome::watch_layout(changed, active).await,
        }
    };
    let redetect = || async {
        import_session_environment().await;
        Wm::detect()
    };
    tokio::select! {
        _ = watching => {}
        message = desktop_changed(wm, redetect, SESSION_POLL) => {
            eprintln!("switchboard: {message}");
            std::process::exit(1);
        }
    }
}

/// Desktop: the program that owns windows and keyboard focus.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wm {
    Hyprland,
    X11,
    I3,
    Niri,
    Kwin,
    Gnome,
}

#[cfg(target_os = "linux")]
impl Wm {
    pub fn detect() -> Option<Wm> {
        if session_var("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            return Some(Wm::Hyprland);
        }
        if i3_socket().is_some() {
            return Some(Wm::I3);
        }
        if niri_socket().is_some_and(|path| path.exists()) {
            return Some(Wm::Niri);
        }
        if hyprland_instance().is_some() {
            return Some(Wm::Hyprland);
        }
        // Xwayland sets DISPLAY too, and X11 would see only its windows.
        if wayland() {
            if kde_session() {
                return Some(Wm::Kwin);
            }
            return gnome::gnome_desktop().then_some(Wm::Gnome);
        }
        if session_var("DISPLAY").is_some() {
            return Some(Wm::X11);
        }
        None
    }

    pub fn name(self) -> &'static str {
        match self {
            Wm::Hyprland => "hyprland",
            Wm::X11 => "x11",
            Wm::I3 => "i3",
            Wm::Niri => "niri",
            Wm::Kwin => "kwin",
            Wm::Gnome => "gnome",
        }
    }

    pub fn focus_strategy(self) -> FocusStrategy {
        match self {
            Wm::Hyprland | Wm::Niri => FocusStrategy::ExactWindow,
            Wm::I3 | Wm::X11 | Wm::Kwin | Wm::Gnome => FocusStrategy::ExactWindowUnreported,
        }
    }

    pub fn expect_focus_change(self) {}

    pub fn frontmost_pid(self) -> Option<i32> {
        None
    }

    pub fn request_accessibility(self) {}

    pub fn available(self) -> bool {
        match self {
            Wm::Hyprland => event_socket().is_some_and(|path| path.exists()),
            Wm::X11 => x11::available(),
            Wm::I3 => i3_socket().is_some_and(|path| path.exists()),
            Wm::Niri => niri_socket().is_some_and(|path| path.exists()),
            Wm::Kwin => kwin_available(),
            Wm::Gnome => gnome::available(),
        }
    }

    pub async fn windows(self) -> io::Result<Vec<Window>> {
        match self {
            Wm::Hyprland => {
                let clients = hyprland_request("j/clients").await?;
                let clients = serde_json::from_slice(&clients).map_err(io::Error::other)?;
                let mut windows = parse_hyprland_windows(&clients);
                // focusHistoryID keeps the last window at 0 on an empty workspace.
                if let Ok(active) = self.active_address().await {
                    for window in &mut windows {
                        window.focused = active.as_deref() == Some(window.address.as_str());
                    }
                }
                TILED
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .freeze(&clients, &mut windows);
                Ok(windows)
            }
            Wm::X11 => x11::windows().await,
            Wm::I3 => Ok(parse_i3_windows(&i3_tree().await?)),
            Wm::Niri => niri_windows().await,
            Wm::Kwin => Ok(parse_kwin_windows(&kwin_report().await?)),
            Wm::Gnome => gnome::windows().await,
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
            Wm::X11 => x11::active_address().await,
            Wm::I3 => Ok(parse_i3_windows(&i3_tree().await?)
                .into_iter()
                .find(|w| w.focused)
                .map(|w| w.address)),
            Wm::Niri => niri_active().await,
            Wm::Kwin => Ok(kwin_active(&kwin_report().await?)),
            Wm::Gnome => gnome::active_address().await,
        }
    }

    pub async fn focus(self, address: &str) -> io::Result<()> {
        match self {
            Wm::Hyprland => focus_hyprland(address).await,
            Wm::X11 => x11::focus(address).await,
            Wm::I3 => focus_i3(address).await,
            Wm::Niri => focus_niri(address).await,
            Wm::Kwin => focus_kwin(address).await,
            Wm::Gnome => gnome::focus(address).await,
        }
    }

    pub async fn missing(self) -> Option<&'static str> {
        match self {
            Wm::Gnome => gnome::missing().await,
            Wm::Hyprland | Wm::X11 | Wm::I3 | Wm::Niri | Wm::Kwin => None,
        }
    }
}
