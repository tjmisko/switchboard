//! Switchboard: discovery, keyboard navigation and a local timeline for
//! coding-agent sessions.
//!
//! One daemon, CLI and dashboard run on Linux and macOS. The platform work sits
//! at the edges, and the layers depend downward only:
//!
//! - [`sys`] is the OS boundary: processes, exits and runtime paths, and on
//!   macOS the desktop.
//! - [`wm`] models windows and [`terminal`] models panes. [`route`] joins them
//!   and [`nav`] dispatches focus.
//! - [`waybar`] and [`board`] are the bars. Both draw the rows in [`present`].
//! - The rest is the shared core: events in ([`collector`], [`hook`],
//!   [`provider`]), state and history ([`model`], [`history`]), and the live
//!   view and timeline out ([`feed`], [`view`], `web`).
//!
//! `docs/design/` has the glossary and the design notes.

#[cfg(target_os = "macos")]
pub mod apple_terminal;
pub mod backfill;
pub mod board;
pub mod announce;
pub mod children;
pub mod claude;
pub mod cli;
pub mod codex;
pub mod collector;
pub mod commodore;
pub mod counters;
pub mod config;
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
pub mod readme;
pub mod process;
pub mod provider;
pub mod query_cli;
pub mod reattach;
#[cfg(feature = "attention")]
pub mod readers;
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

pub use model::events::Event;
pub use harness::Harness;
pub use process::Process;
pub use model::switchboard::Switchboard;

pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("BUILD_REVISION"));
