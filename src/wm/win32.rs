//! Windows as a window manager: top-level windows through Win32. A stub for now:
//! no desktop is detected, so `setup --check` and navigation report "no desktop
//! backend" as on a Linux box with no session. Querying the stub directly fails
//! with `Unsupported`; it never answers like a working, empty desktop.
//!
//! WINDOWS-TODO(W3): EnumWindows for the list (address = the HWND in hex,
//! `0x...`), GetForegroundWindow for the active window, SetForegroundWindow
//! (with the AttachThreadInput/ALT dance) for focus, and SetWinEventHook
//! (EVENT_SYSTEM_FOREGROUND, EVENT_OBJECT_CREATE/DESTROY/NAMECHANGE) for
//! `watch_layout`. WezTerm windows join panes by the `[sbw:GUI:WINDOW]` title
//! marker, as on macOS.

use super::Window;
use crate::nav::focus::FocusStrategy;
use std::io;

/// Desktop: the program that owns windows and keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wm {
    /// The Windows shell: every top-level window, addressed by HWND. Not
    /// constructed until W3 lands.
    #[allow(dead_code)]
    Win32,
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "window focus is not implemented on Windows yet",
    )
}

impl Wm {
    // WINDOWS-TODO(W3): `Some(Wm::Win32)` once the backend works. Until then no
    // desktop is reported, so callers take their "no desktop" path.
    pub fn detect() -> Option<Wm> {
        None
    }

    pub fn name(self) -> &'static str {
        "windows"
    }

    /// Focus lands on the exact window, and the foreground event confirms it.
    pub fn focus_strategy(self) -> FocusStrategy {
        FocusStrategy::ExactWindow
    }

    pub fn expect_focus_change(self) {}

    // WINDOWS-TODO(W3): GetForegroundWindow, then GetWindowThreadProcessId.
    pub fn frontmost_pid(self) -> Option<i32> {
        None
    }

    pub fn request_accessibility(self) {}

    // WINDOWS-TODO(W3): true once the backend works.
    pub fn available(self) -> bool {
        false
    }

    // WINDOWS-TODO(W3): EnumWindows over visible, unowned top-level windows.
    pub async fn windows(self) -> io::Result<Vec<Window>> {
        Err(unsupported())
    }

    // WINDOWS-TODO(W3): GetForegroundWindow as `0x...`.
    pub async fn active_address(self) -> io::Result<Option<String>> {
        Err(unsupported())
    }

    // WINDOWS-TODO(W3): SetForegroundWindow on the parsed HWND.
    pub async fn focus(self, _address: &str) -> io::Result<()> {
        Err(unsupported())
    }
}

// WINDOWS-TODO(W3): a SetWinEventHook thread that notifies `changed` and sends the
// foreground window to `active`. Until then no desktop is reported.
pub async fn watch_layout(
    _changed: std::sync::Arc<tokio::sync::Notify>,
    _active: tokio::sync::watch::Sender<Option<String>>,
    desktop: tokio::sync::watch::Sender<Option<Wm>>,
) {
    desktop.send_replace(Wm::detect());
    std::future::pending::<()>().await;
}
