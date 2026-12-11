//! Switchboard: discovery, keyboard navigation, and history for
//! coding-agent sessions.
//!
//! # Shared core
//!
//! - Events in: [`collector`], [`hook`], [`report`].
//! - State and history: [`model`], [`history`].
//! - Live status out: [`feed`].
//! - Timeline out: [`view`], served by `web`.
//!
//! # Platform and environment specific code
//!
//! - [`sys`] is the OS boundary: processes, exits, runtime paths, and the macOS desktop.
//! - [`wm`] models windows and [`terminal`] models panes.
//! - [`route`] joins panes to windows.
//! - [`nav`] dispatches focus.
//! - [`bar`] prints a session strip for any status bar; [`board`] draws it
//!   natively, in the macOS menu bar or on a Wayland layer surface. Both
//!   read the rows in [`present`].
//!
//! `docs/design/` has the glossary and the design notes.

pub mod adapter;
pub mod announce;
pub mod app_window;
pub mod backfill;
pub mod bar;
pub mod board;
pub mod children;
pub mod claude;
pub mod cli;
pub mod codex;
pub mod collector;
pub mod config;
pub mod counters;
pub mod explain;
pub mod federation;
pub mod feed;
pub mod harness;
pub mod history;
pub mod hook;
pub mod ipc;
pub mod journal;
pub mod keys;
pub mod limit;
pub mod local;
pub mod model;
pub mod mux;
pub mod names;
pub mod nav;
pub mod opencode;
pub mod pi;
pub mod plan;
pub mod present;
pub mod pricing;
pub mod process;
pub mod query_cli;
pub mod reader_wire;
#[cfg(feature = "attention")]
pub mod readers;
pub mod reattach;
pub mod remote;
pub mod report;
pub mod route;
pub mod scan;
pub mod settled;
pub mod setup;
pub mod stored;
pub mod stream;
pub mod summary;
pub mod sys;
pub mod task_source;
pub mod terminal;
pub mod transcript;
pub mod utils;
pub mod view;
pub mod waits;
#[cfg(feature = "dashboard")]
pub mod web;
#[cfg(all(target_os = "linux", feature = "attention"))]
pub mod window_context;
pub mod wire;
pub mod wm;

pub use harness::Harness;
pub use model::events::Event;
pub use model::switchboard::Switchboard;
pub use process::Process;

pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), "+", env!("BUILD_REVISION"));
