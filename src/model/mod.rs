//! Shared Switchboard core: agents, events, status, and store.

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
pub mod workflows;
