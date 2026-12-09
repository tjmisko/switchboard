//! Terminals and terminal panes. One `match` arm per backend.

use crate::{model::location::Location, model::status::Status, route::WindowHint};
use std::{io, time::Duration};

#[cfg(target_os = "macos")]
pub mod apple_terminal;
pub mod applescript;
#[cfg(target_os = "macos")]
pub mod ghostty;
pub mod herdr_app;
#[cfg(target_os = "macos")]
pub mod iterm2;
mod kitty;
#[cfg(target_os = "linux")]
mod pty_owner;
mod wezterm;
pub use crate::mux::tmux::*;
pub use kitty::*;
#[cfg(target_os = "linux")]
pub use pty_owner::*;
pub use wezterm::*;

pub async fn command(program: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args);
    output(cmd).await
}

pub(crate) async fn output(mut cmd: tokio::process::Command) -> io::Result<Vec<u8>> {
    cmd.kill_on_drop(true);
    spawn(cmd, &crate::counters::SPAWNS_OTHER).await
}

async fn spawn(
    mut cmd: tokio::process::Command,
    spawns: &std::sync::atomic::AtomicU64,
) -> io::Result<Vec<u8>> {
    crate::counters::add(spawns, 1);
    let start = std::time::Instant::now();
    let out = tokio::time::timeout(Duration::from_millis(750), cmd.output()).await;
    crate::counters::since(&crate::counters::SPAWN_US, start);
    let out = out??;
    if !out.status.success() {
        return Err(io::Error::other("desktop command failed"));
    }
    Ok(out.stdout)
}

pub fn tty_number(path: &str) -> Option<i32> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.rdev();
    Some(dev as i32)
}

/// Terminal: a program that owns panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    WezTerm,
    Kitty,
    #[cfg(target_os = "linux")]
    Foot,
    #[cfg(target_os = "linux")]
    Alacritty,
    Tmux,
    #[cfg(target_os = "linux")]
    Herdr,
    #[cfg(target_os = "linux")]
    Zellij,
    HerdrApp,
    /// macOS Terminal.app, driven over AppleScript.
    #[cfg(target_os = "macos")]
    AppleTerminal,
    #[cfg(target_os = "macos")]
    Ghostty,
    #[cfg(target_os = "macos")]
    ITerm2,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneHandle {
    WezTerm {
        socket: Option<std::path::PathBuf>,
        gui: Option<i64>,
        window: u64,
        pane: u64,
    },
    Kitty {
        socket: std::path::PathBuf,
        window: u64,
    },
    Window,
    Tmux {
        socket: std::path::PathBuf,
        pane: String,
        client: String,
    },
    #[cfg(target_os = "linux")]
    Herdr {
        socket: std::path::PathBuf,
        pane: String,
    },
    HerdrApp {
        socket: std::path::PathBuf,
        terminal: String,
        pane: String,
    },
    #[cfg(target_os = "linux")]
    Zellij {
        session: String,
        pane: u32,
    },
    /// The tab whose tty is `tty` in the Terminal.app window whose id is `window`.
    #[cfg(target_os = "macos")]
    AppleTerminal {
        window: u64,
        tty: String,
    },
    #[cfg(target_os = "macos")]
    Ghostty {
        tty: String,
    },
    #[cfg(target_os = "macos")]
    ITerm2 {
        tty: String,
    },
}

pub struct LastGood<T> {
    held: std::collections::HashMap<String, (std::time::Instant, T)>,
    ttl: Duration,
}

impl<T: Clone> LastGood<T> {
    pub fn new(ttl: Duration) -> Self {
        Self {
            held: std::collections::HashMap::new(),
            ttl,
        }
    }

    pub fn take(&mut self, key: &str, result: io::Result<T>, now: std::time::Instant) -> Option<T> {
        self.held
            .retain(|_, (at, _)| now.duration_since(*at) < self.ttl);
        match result {
            Ok(value) => {
                self.held.insert(key.into(), (now, value.clone()));
                Some(value)
            }
            Err(_) => self.held.get(key).map(|(_, value)| value.clone()),
        }
    }
}

static LAST_PANES: std::sync::LazyLock<std::sync::Mutex<LastGood<Vec<Pane>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(LastGood::new(Duration::from_secs(10))));

pub fn last_good_panes(key: &str, result: io::Result<Vec<Pane>>) -> Option<Vec<Pane>> {
    let fresh = result.is_ok();
    let mut panes = LAST_PANES.lock().unwrap_or_else(|e| e.into_inner()).take(
        key,
        result,
        std::time::Instant::now(),
    )?;
    if !fresh {
        for pane in &mut panes {
            pane.title.clear();
        }
    }
    Some(panes)
}

/// Pane: the smallest thing a terminal can bring forward by itself.
#[derive(Clone, Debug)]
pub struct Pane {
    pub tty: i32,
    pub terminal: Terminal,
    pub handle: PaneHandle,
    pub window: WindowHint,
    pub focused: bool,
    pub tab: u64,
    pub col: u64,
    pub row: u64,
    pub title: String,
}

impl Pane {
    pub fn location(&self) -> crate::model::location::Location {
        crate::model::location::Location::Tty(self.tty)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnFailure {
    FailRefresh,
    Skip,
    KeepLastGood,
}

pub struct Spec {
    pub name: &'static str,
    pub process: &'static str,
    pub window_classes: &'static [&'static str],
    pub on_failure: OnFailure,
    pub raises_own_window: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Found {
    pub panes: Vec<Pane>,
    pub status: std::collections::HashMap<Location, Status>,
}

static LAST_FOUND: std::sync::LazyLock<std::sync::Mutex<LastGood<Found>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(LastGood::new(Duration::from_secs(10))));

pub fn last_good_found(key: &str, result: io::Result<Found>) -> Option<Found> {
    let fresh = result.is_ok();
    let mut found = LAST_FOUND.lock().unwrap_or_else(|e| e.into_inner()).take(
        key,
        result,
        std::time::Instant::now(),
    )?;
    if !fresh {
        for pane in &mut found.panes {
            pane.title.clear();
        }
    }
    Some(found)
}

pub async fn gather<Fut>(
    terminals: &[Terminal],
    windows: &[crate::wm::Window],
    installed: impl Fn(Terminal) -> bool,
    scan: impl Fn(Terminal) -> Fut,
    mut hold: impl FnMut(&str, io::Result<Found>) -> Option<Found>,
) -> io::Result<Found>
where
    Fut: std::future::Future<Output = io::Result<Found>>,
{
    let mut all = Found::default();
    for terminal in terminals.iter().copied() {
        if !terminal.asked(windows, &installed) {
            continue;
        }
        let found = match (scan(terminal).await, terminal.on_failure()) {
            (Ok(found), OnFailure::FailRefresh | OnFailure::Skip) => found,
            (Err(error), OnFailure::FailRefresh) => return Err(error),
            (Err(_), OnFailure::Skip) => continue,
            (result, OnFailure::KeepLastGood) => match hold(terminal.name(), result) {
                Some(found) => found,
                None => continue,
            },
        };
        all.panes.extend(found.panes);
        all.status.extend(found.status);
    }
    Ok(all)
}

impl Terminal {
    pub const ALL: &[Terminal] = &[
        Terminal::WezTerm,
        Terminal::Kitty,
        #[cfg(target_os = "linux")]
        Terminal::Foot,
        #[cfg(target_os = "linux")]
        Terminal::Alacritty,
        Terminal::Tmux,
        #[cfg(target_os = "linux")]
        Terminal::Herdr,
        #[cfg(target_os = "linux")]
        Terminal::Zellij,
        Terminal::HerdrApp,
        #[cfg(target_os = "macos")]
        Terminal::AppleTerminal,
        #[cfg(target_os = "macos")]
        Terminal::Ghostty,
        #[cfg(target_os = "macos")]
        Terminal::ITerm2,
    ];

    fn spec(self) -> &'static Spec {
        match self {
            Terminal::WezTerm => &wezterm::SPEC,
            Terminal::Kitty => &kitty::SPEC,
            #[cfg(target_os = "linux")]
            Terminal::Foot => &pty_owner::FOOT,
            #[cfg(target_os = "linux")]
            Terminal::Alacritty => &pty_owner::ALACRITTY,
            Terminal::Tmux => &crate::mux::tmux::SPEC,
            #[cfg(target_os = "linux")]
            Terminal::Herdr => &crate::mux::herdr::SPEC,
            #[cfg(target_os = "linux")]
            Terminal::Zellij => &crate::mux::zellij::SPEC,
            Terminal::HerdrApp => &herdr_app::SPEC,
            #[cfg(target_os = "macos")]
            Terminal::AppleTerminal => &apple_terminal::SPEC,
            #[cfg(target_os = "macos")]
            Terminal::Ghostty => &ghostty::SPEC,
            #[cfg(target_os = "macos")]
            Terminal::ITerm2 => &iterm2::SPEC,
        }
    }

    pub fn name(self) -> &'static str {
        self.spec().name
    }

    pub fn window_classes(self) -> &'static [&'static str] {
        self.spec().window_classes
    }

    pub fn owns_window(self, class: &str) -> bool {
        let class = class.to_lowercase();
        let classes = self.window_classes();
        match self {
            Terminal::WezTerm => classes.iter().any(|c| class.contains(c)),
            Terminal::Kitty => classes.iter().any(|c| class.contains(c)),
            _ => classes.contains(&class.as_str()),
        }
    }

    pub fn on_failure(self) -> OnFailure {
        self.spec().on_failure
    }

    pub fn asked(
        self,
        windows: &[crate::wm::Window],
        installed: impl Fn(Terminal) -> bool,
    ) -> bool {
        if self.window_classes().is_empty() {
            return installed(self);
        }
        windows.iter().any(|window| self.owns_window(&window.class))
    }

    fn lookup(self, found: impl Fn(&str) -> bool) -> bool {
        match self {
            Terminal::WezTerm => found("wezterm"),
            Terminal::Kitty => found("kitty"),
            #[cfg(target_os = "linux")]
            Terminal::Foot => found("foot"),
            #[cfg(target_os = "linux")]
            Terminal::Alacritty => found("alacritty"),
            Terminal::Tmux => found("tmux"),
            #[cfg(target_os = "linux")]
            Terminal::Herdr => found("herdr") && crate::mux::herdr::running(),
            #[cfg(target_os = "linux")]
            Terminal::Zellij => found("zellij"),
            Terminal::HerdrApp => herdr_app::running(),
            #[cfg(target_os = "macos")]
            Terminal::AppleTerminal => apple_terminal::running().is_some(),
            #[cfg(target_os = "macos")]
            Terminal::Ghostty => ghostty::running().is_some(),
            #[cfg(target_os = "macos")]
            Terminal::ITerm2 => iterm2::running().is_some(),
        }
    }

    pub fn available(self) -> bool {
        self.lookup(on_path)
    }

    pub fn present(self, procs: &[crate::sys::Stat]) -> bool {
        let process = self.spec().process;
        procs
            .iter()
            .any(|stat| stat.comm.split(':').next() == Some(process))
    }

    pub async fn scan(self, windows: &[crate::wm::Window]) -> io::Result<Found> {
        #[cfg(target_os = "linux")]
        if self == Terminal::Herdr {
            let scan = crate::mux::herdr::scan().await?;
            return Ok(Found {
                panes: scan.panes,
                status: scan
                    .status
                    .into_iter()
                    .map(|(tty, status)| (Location::Tty(tty), Status::from_u8(status)))
                    .collect(),
            });
        }
        if self == Terminal::HerdrApp {
            let scan = herdr_app::scan().await?;
            return Ok(Found {
                panes: scan.panes,
                status: scan
                    .status
                    .into_iter()
                    .map(|(tty, status)| (Location::Tty(tty), Status::from_u8(status)))
                    .collect(),
            });
        }
        Ok(Found {
            panes: self.panes(windows).await?,
            status: Default::default(),
        })
    }

    /// Whether activating a pane also raises its window and activates the app.
    pub fn raises_own_window(self) -> bool {
        self.spec().raises_own_window
    }

    pub async fn panes(self, windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
        match self {
            Terminal::WezTerm => wezterm_panes(windows).await,
            Terminal::Kitty => kitty_panes(windows).await,
            #[cfg(target_os = "linux")]
            Terminal::Foot | Terminal::Alacritty => {
                let windows = windows.to_vec();
                tokio::task::spawn_blocking(move || pty_owner_panes(self, &windows, cached_scan))
                    .await
                    .map_err(io::Error::other)
            }
            Terminal::Tmux => tmux_panes().await,
            #[cfg(target_os = "linux")]
            Terminal::Herdr => Ok(crate::mux::herdr::scan().await?.panes),
            #[cfg(target_os = "linux")]
            Terminal::Zellij => crate::mux::zellij::panes().await,
            Terminal::HerdrApp => Ok(herdr_app::scan().await?.panes),
            #[cfg(target_os = "macos")]
            Terminal::AppleTerminal => apple_terminal::panes().await,
            #[cfg(target_os = "macos")]
            Terminal::Ghostty => ghostty::panes().await,
            #[cfg(target_os = "macos")]
            Terminal::ITerm2 => iterm2::panes().await,
        }
    }

    pub async fn activate(self, handle: &PaneHandle) -> io::Result<()> {
        match (self, handle) {
            (
                Terminal::WezTerm,
                PaneHandle::WezTerm {
                    socket, pane: id, ..
                },
            ) => {
                wezterm(
                    socket.as_deref(),
                    &["activate-pane", "--pane-id", &id.to_string()],
                )
                .await?;
                Ok(())
            }
            (Terminal::Kitty, PaneHandle::Kitty { socket, window }) => {
                kitty(
                    socket,
                    &["focus-window", "--match", &format!("id:{window}")],
                )
                .await?;
                Ok(())
            }
            (_, PaneHandle::Window) => Ok(()),
            (
                Terminal::Tmux,
                PaneHandle::Tmux {
                    socket,
                    pane,
                    client,
                },
            ) => {
                tmux(
                    socket,
                    &[
                        "select-window",
                        "-t",
                        pane,
                        ";",
                        "select-pane",
                        "-t",
                        pane,
                        ";",
                        "switch-client",
                        "-c",
                        client,
                        "-t",
                        pane,
                    ],
                )
                .await?;
                Ok(())
            }
            #[cfg(target_os = "linux")]
            (Terminal::Herdr, PaneHandle::Herdr { socket, pane }) => {
                crate::mux::herdr::focus(socket, pane).await
            }
            #[cfg(target_os = "linux")]
            (Terminal::Zellij, PaneHandle::Zellij { session, pane }) => {
                crate::mux::zellij::focus(session, *pane).await
            }
            (
                Terminal::HerdrApp,
                PaneHandle::HerdrApp {
                    socket,
                    terminal,
                    pane,
                },
            ) => herdr_app::focus(socket, terminal, pane).await,
            #[cfg(target_os = "macos")]
            (Terminal::AppleTerminal, PaneHandle::AppleTerminal { window, tty, .. }) => {
                apple_terminal::focus(*window, tty).await
            }
            #[cfg(target_os = "macos")]
            (Terminal::Ghostty, PaneHandle::Ghostty { tty }) => ghostty::focus(tty).await,
            #[cfg(target_os = "macos")]
            (Terminal::ITerm2, PaneHandle::ITerm2 { tty }) => iterm2::focus(tty).await,
            _ => Err(io::Error::other("pane handle does not match terminal")),
        }
    }

    pub async fn is_active(self, handle: &PaneHandle) -> io::Result<bool> {
        match (self, handle) {
            (
                Terminal::WezTerm,
                PaneHandle::WezTerm {
                    socket,
                    gui: Some(gui),
                    pane: id,
                    ..
                },
            ) => Ok(gui_focused_pane(socket.as_deref(), *gui).await? == Some(*id)),
            (
                Terminal::WezTerm,
                PaneHandle::WezTerm {
                    socket,
                    window,
                    pane: id,
                    ..
                },
            ) => {
                let panes = panes_for(socket.as_deref()).await?;
                Ok(panes.as_array().is_some_and(|ps| {
                    ps.iter().any(|p| {
                        p["pane_id"] == *id && p["window_id"] == *window && p["is_active"] == true
                    })
                }))
            }
            (Terminal::Kitty, PaneHandle::Kitty { socket, window }) => {
                let ls = kitty_ls(socket).await?;
                Ok(kitty_windows(&ls).any(|w| w["id"] == *window && w["is_focused"] == true))
            }
            (_, PaneHandle::Window) => Ok(true),
            (
                Terminal::Tmux,
                PaneHandle::Tmux {
                    socket,
                    pane,
                    client,
                },
            ) => {
                let out = tmux(
                    socket,
                    &[
                        "display-message",
                        "-p",
                        "-c",
                        client,
                        "-t",
                        pane,
                        "#{pane_active}#{window_active}#{==:#{client_session},#{session_name}}",
                    ],
                )
                .await?;
                Ok(out.trim_ascii() == b"111")
            }
            #[cfg(target_os = "linux")]
            (Terminal::Herdr, PaneHandle::Herdr { socket, pane }) => {
                crate::mux::herdr::is_focused(socket, pane).await
            }
            #[cfg(target_os = "linux")]
            (Terminal::Zellij, PaneHandle::Zellij { session, pane }) => {
                crate::mux::zellij::is_focused(session, *pane).await
            }
            (Terminal::HerdrApp, PaneHandle::HerdrApp { socket, pane, .. }) => {
                herdr_app::is_focused(socket, pane).await
            }
            #[cfg(target_os = "macos")]
            (Terminal::AppleTerminal, PaneHandle::AppleTerminal { window, tty, .. }) => {
                apple_terminal::is_selected(*window, tty).await
            }
            #[cfg(target_os = "macos")]
            (Terminal::Ghostty, PaneHandle::Ghostty { tty }) => ghostty::is_focused(tty).await,
            #[cfg(target_os = "macos")]
            (Terminal::ITerm2, PaneHandle::ITerm2 { tty }) => iterm2::is_focused(tty).await,
            _ => Err(io::Error::other("pane handle does not match terminal")),
        }
    }
}

fn on_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            std::fs::metadata(dir.join(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalApp {
    pub pid: i32,
    pub class: &'static str,
    pub windows: AppWindows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppWindows {
    Marked,
    Scripted,
}

/// Executable-name prefixes of terminals whose windows go through Accessibility.
#[cfg(target_os = "macos")]
const AX_TERMINALS: &[&str] = &["wezterm-gui"];

#[cfg(target_os = "macos")]
pub fn marks_windows(pid: i32) -> bool {
    crate::sys::stat(pid).is_ok_and(|stat| {
        stat.is_some_and(|stat| AX_TERMINALS.iter().any(|name| stat.comm.starts_with(name)))
    })
}

#[cfg(target_os = "macos")]
pub fn running_apps() -> Vec<TerminalApp> {
    let mut apps = wezterm_socket_dir()
        .map(|dir| marked_apps(&dir, marks_windows))
        .unwrap_or_default();
    apps.extend(kitty_apps(&crate::sys::recent(crate::sys::RECENT)));
    apps.extend(apple_terminal::running().map(|pid| TerminalApp {
        pid,
        class: "terminal",
        windows: AppWindows::Scripted,
    }));
    apps.extend(ghostty::running().map(|pid| TerminalApp {
        pid,
        class: "ghostty",
        windows: AppWindows::Scripted,
    }));
    apps.extend(iterm2::running().map(|pid| TerminalApp {
        pid,
        class: "iterm2",
        windows: AppWindows::Scripted,
    }));
    apps
}
