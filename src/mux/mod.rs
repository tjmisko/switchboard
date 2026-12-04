//! Terminal multiplexers: herdr and tmux.

#[cfg(target_os = "linux")]
pub mod herdr;
pub mod tmux;
