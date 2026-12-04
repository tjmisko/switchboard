//! Where Codex keeps its files.

use std::path::PathBuf;

fn dot_codex() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".codex")
}

pub fn home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(dot_codex)
}

pub fn index() -> PathBuf {
    std::env::var_os("SWITCHBOARD_CODEX_INDEX")
        .map(PathBuf::from)
        .unwrap_or_else(|| dot_codex().join("session_index.jsonl"))
}

pub fn sessions() -> PathBuf {
    std::env::var_os("SWITCHBOARD_CODEX_INDEX")
        .map(PathBuf::from)
        .and_then(|index| Some(index.parent()?.join("sessions")))
        .unwrap_or_else(|| dot_codex().join("sessions"))
}
