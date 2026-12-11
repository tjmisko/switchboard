//! macOS: the process table through sysctl, exits through kqueue, and the desktop
//! through CoreGraphics, the Carbon process manager and Accessibility.
//!
//! `cf` and `appkit` are the FFI toolkit the files here and the board's status item
//! build on; the rest is the `sys` API.

pub(crate) mod appkit;
mod ax;
pub(crate) mod cf;
mod desktop;
pub(crate) mod hotkeys;
mod proc;
mod spaces;
mod watch;

pub use appkit::open_url;
pub use ax::{
    ax_focused_title, ax_menu_window_titles, ax_press_menu_window, ax_raise, ax_trusted, ax_windows,
};
pub use desktop::{activate_app, frontmost_pid};
pub use hotkeys::run_hotkeys;
pub use proc::*;
pub use spaces::{WindowPlace, window_places};
pub use watch::{DirWatch, watch_dir};

/// One window of an application as the Accessibility API reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxWindow {
    pub title: String,
    pub focused: bool,
    pub main: bool,
    /// The window server's id for the window; None for one read from the Window menu.
    pub id: Option<u32>,
}
