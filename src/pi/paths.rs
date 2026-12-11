//! Where pi keeps its session files.

use std::path::{Path, PathBuf};

fn agent_dir() -> PathBuf {
    std::env::var_os("PI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".pi/agent")
        })
}

pub fn sessions() -> PathBuf {
    std::env::var_os("SWITCHBOARD_PI_SESSIONS")
        .or_else(|| std::env::var_os("PI_CODING_AGENT_SESSION_DIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| agent_dir().join("sessions"))
}

fn project(base: &Path, cwd: &Path) -> PathBuf {
    let cwd = cwd.to_string_lossy();
    let cwd = cwd.strip_prefix(['/', '\\']).unwrap_or(&cwd);
    base.join(format!("--{}--", cwd.replace(['/', '\\', ':'], "-")))
}

fn find(dir: &Path, suffix: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .take(4096)
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(suffix))
                && path.is_file()
        })
}

// Files are `<timestamp>_<session>.jsonl`, in a directory per cwd or, with a custom
// session directory, directly in it.
pub fn transcript(base: &Path, session: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let suffix = format!("_{session}.jsonl");
    if let Some(path) = cwd.and_then(|cwd| find(&project(base, cwd), &suffix)) {
        return Some(path);
    }
    if let Some(path) = find(base, &suffix) {
        return Some(path);
    }
    std::fs::read_dir(base)
        .ok()?
        .take(4096)
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .find_map(|entry| find(&entry.path(), &suffix))
}

// A subagent saves its session in `<parent file without .jsonl>/subagents/`, named like any
// other session file; its session id is its agent id.
pub fn children(transcript: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(transcript.with_extension("").join("subagents")) else {
        return Vec::new();
    };
    entries
        .take(4096)
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name();
            let (_, id) = name.to_str()?.strip_suffix(".jsonl")?.rsplit_once('_')?;
            crate::transcript::safe_id(id).then(|| (id.to_owned(), entry.path()))
        })
        .collect()
}
