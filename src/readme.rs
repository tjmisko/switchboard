//! Reads the name frontmatter of a project's README.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

const MAX_README: u64 = 64 * 1024;
const MAX_FIELD: usize = 128;
const MAX_ALIASES: usize = 32;
const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frontmatter {
    pub name: Option<String>,
    pub canonical: Option<String>,
    pub short: Option<String>,
    pub aliases: Vec<String>,
}

fn scalar(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let raw = match raw.chars().next() {
        Some(q @ ('"' | '\'')) => raw[1..].split(q).next().unwrap_or(""),
        _ => raw.split(" #").next().unwrap_or(""),
    };
    let text: String = raw.chars().filter(|c| !c.is_control()).take(MAX_FIELD).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

pub fn parse(text: &str) -> Option<Frontmatter> {
    let mut lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut out = Frontmatter::default();
    let mut in_aliases = false;
    let mut closed = false;
    for line in lines {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        if in_aliases {
            if let Some(item) = line.trim_start().strip_prefix('-') {
                if out.aliases.len() < MAX_ALIASES {
                    out.aliases.extend(scalar(item));
                }
                continue;
            }
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                continue;
            }
            in_aliases = false;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.starts_with(char::is_whitespace) {
            continue;
        }
        match key.trim() {
            "name" => out.name = scalar(value),
            "canonical" => out.canonical = scalar(value),
            "short" => out.short = scalar(value),
            "aliases" => {
                let value = value.trim();
                match value.strip_prefix('[') {
                    Some(inner) => {
                        let inner = inner.split(']').next().unwrap_or("");
                        out.aliases = inner.split(',').filter_map(scalar).take(MAX_ALIASES).collect();
                    }
                    None => in_aliases = value.is_empty(),
                }
            }
            _ => {}
        }
    }
    (closed && out != Frontmatter::default()).then_some(out)
}

type Cached = (Option<SystemTime>, Option<Frontmatter>);

static CACHE: Mutex<Option<HashMap<PathBuf, Cached>>> = Mutex::new(None);

fn load(file: &Path) -> Option<Frontmatter> {
    let meta = std::fs::metadata(file).ok()?;
    if !meta.is_file() || meta.len() > MAX_README {
        return None;
    }
    let stamp = meta.modified().ok();
    let mut guard = CACHE.lock().ok()?;
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some((seen, parsed)) = cache.get(file)
        && *seen == stamp
    {
        return parsed.clone();
    }
    let parsed = std::fs::read(file)
        .ok()
        .and_then(|bytes| parse(&String::from_utf8_lossy(&bytes)));
    cache.insert(file.to_owned(), (stamp, parsed.clone()));
    parsed
}

pub fn find(cwd: &Path) -> Option<Frontmatter> {
    cwd.ancestors()
        .take(MAX_DEPTH)
        .find_map(|dir| load(&dir.join("README.md")))
}
