//! The core: agents, events, status and the store. No terminal, desktop or database in it.

pub mod agents;
pub mod bursts;
pub mod commands;
pub mod events;
pub mod ingest;
pub mod live;
pub mod location;
#[cfg(feature = "attention")]
pub mod operator;
pub mod spans;
pub mod status;
pub mod switchboard;
pub mod tasks;
