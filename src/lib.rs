//! Switchboard: discovery, keyboard navigation, and history for
//! coding-agent sessions.
//!
//! - **Shared Core**:
//!     - Events in [`collector`], [`hook`], [`provider`];
//!     - State and history in [`model`], [`history`];
//!     - Live-published status in [`feed`];
//!     - ... [`view`]
//!     - `web`).
//!
//! - **Platform and Environment Specific Code**:
//!     - [`sys`] contains the OS boundary: processes, exits, runtime paths, and macOS desktop.
//!     - [`wm`] models windows and [`terminal`] models panes.
//!     - [`route`] joins windows and terminals
//!     - [`nav`] dispatches focus.
//!     - [`waybar`] and [`board`] are the bars. Both draw the rows in [`present`].
//! `docs/design/` has the glossary and the design notes.

pub mod announce;
#[cfg(target_os = "macos")]
pub mod apple_terminal;
pub mod backfill;
pub mod board;
pub mod children;
pub mod claude;
pub mod cli;
pub mod codex;
pub mod collector;
pub mod commodore;
pub mod config;
pub mod counters;
pub mod explain;
pub mod federation;
pub mod feed;
pub mod harness;
#[cfg(target_os = "linux")]
pub mod herdr;
pub mod herdr_app;
pub mod history;
pub mod hook;
pub mod journal;
pub mod keys;
pub mod limit;
pub mod limpid;
pub mod model;
pub mod names;
pub mod nav;
pub mod plan;
pub mod present;
pub mod pricing;
pub mod process;
pub mod provider;
pub mod query_cli;
#[cfg(feature = "attention")]
pub mod readers;
pub mod readme;
pub mod reattach;
pub mod remote;
pub mod route;
pub mod scan;
pub mod settled;
pub mod setup;
pub mod stored;
pub mod stream;
pub mod summary;
pub mod sys;
pub mod terminal;
pub mod transcript;
pub mod utils;
pub mod view;
pub mod waits;
pub mod waybar;
#[cfg(feature = "dashboard")]
pub mod web;
pub mod wire;
pub mod wm;
pub mod workflows;
#[cfg(target_os = "linux")]
pub mod x11;

pub use harness::Harness;
pub use model::events::Event;
pub use model::switchboard::Switchboard;
pub use process::Process;

pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("BUILD_REVISION"));
