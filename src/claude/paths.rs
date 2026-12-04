//! Where Claude Code keeps its files.

use crate::model::live::Target;
use std::path::{Path, PathBuf};

fn home(tail: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(tail)
}

pub fn projects() -> PathBuf {
    std::env::var_os("SWITCHBOARD_CLAUDE_PROJECTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home(".claude/projects"))
}

pub fn sessions() -> PathBuf {
    std::env::var_os("SWITCHBOARD_CLAUDE_SESSIONS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home(".claude/sessions"))
}

pub fn credentials() -> PathBuf {
    std::env::var_os("SWITCHBOARD_CLAUDE_CREDENTIALS")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(|dir| PathBuf::from(dir).join(".credentials.json"))
        })
        .unwrap_or_else(|| home(".claude/.credentials.json"))
}

fn project(base: &Path, cwd: &Path) -> PathBuf {
    let encoded: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    base.join(encoded)
}

pub(crate) fn project_dir(base: &Path, root: &Target, session: &str) -> Option<PathBuf> {
    let project = project(base, root.cwd.as_ref()?);
    if project.join(format!("{session}.jsonl")).exists() || project.join(session).exists() {
        return Some(project);
    }
    let dirs = std::fs::read_dir(base).ok()?;
    dirs.take(512)
        .filter_map(Result::ok)
        .find(|d| {
            d.file_type().is_ok_and(|t| t.is_dir())
                && (d.path().join(format!("{session}.jsonl")).is_file()
                    || d.path().join(session).is_dir())
        })
        .map(|d| d.path())
}

pub fn transcript(base: &Path, session: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let name = format!("{session}.jsonl");
    if let Some(cwd) = cwd {
        let path = project(base, cwd).join(&name);
        if path.is_file() {
            return Some(path);
        }
    }
    std::fs::read_dir(base)
        .ok()?
        .take(4096)
        .filter_map(Result::ok)
        .map(|project| project.path().join(&name))
        .find(|path| path.is_file())
}
