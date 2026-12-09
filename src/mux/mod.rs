//! Terminal multiplexers: herdr and tmux.

#[cfg(target_os = "linux")]
pub mod herdr;
#[cfg(target_os = "linux")]
pub mod ss;
pub mod tmux;
#[cfg(target_os = "linux")]
pub mod zellij;
