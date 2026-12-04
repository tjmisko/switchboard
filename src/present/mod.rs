//! Reads `live.json` into rows and cells.

use crate::{
    config,
    model::status::Status,
    process::{self, ProcessKey},
};
use serde_json::Value;
use std::{io, os::unix::fs::PermissionsExt, path::Path};

pub mod pick;
pub mod polybar;
pub mod summary;
pub mod waybar;

pub use waybar::{circles, frame, slot_width, slots};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Feed {
    pub version: u64,
    pub publisher: Option<ProcessKey>,
    pub rows: Vec<Row>,
}

/// One session as live.json describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub selector: String,
    pub title: String,
    pub project: String,
    pub cwd: String,
    pub agent: String,
    pub status: Status,
    pub suspended: bool,
    pub stale: bool,
    pub focused: bool,
    pub remote: bool,
    pub navigable: bool,
    pub nested: bool,
    pub pid: Option<i64>,
    pub observed_at: Option<i64>,
    pub status_since: Option<i64>,
    pub children: u64,
    pub workspace: Option<i64>,
}

fn selector_of(row: &Value) -> String {
    if row["remote"] == true
        && let Some(selector) = row["selector"].as_str()
    {
        return selector.to_owned();
    }
    if let (None, Some(serial)) = (row["pid"].as_i64(), row["serial"].as_u64()) {
        return format!("{}:{serial}", row["agent"].as_str().unwrap_or_default());
    }
    format!(
        "boot:{}:pid:{}:start:{}",
        row["boot"].as_str().unwrap_or_default(),
        row["pid"].as_i64().unwrap_or(0),
        row["starttime"].as_u64().unwrap_or(0)
    )
}

fn text(row: &Value, field: &str) -> String {
    row[field].as_str().unwrap_or_default().to_owned()
}

impl Row {
    pub fn from_json(row: &Value) -> Row {
        Row {
            selector: selector_of(row),
            title: text(row, "title"),
            project: text(row, "project"),
            cwd: text(row, "cwd"),
            agent: text(row, "agent"),
            status: Status::from_json(&row["status"]),
            suspended: row["suspended"] == true,
            stale: row["stale"] == true,
            focused: row["focused"] == true,
            remote: row["remote"] == true,
            navigable: row["navigable"]
                .as_bool()
                .unwrap_or_else(|| row["tty"].as_i64().is_some_and(|tty| tty != 0)),
            nested: row["parent"].is_object(),
            pid: row["pid"].as_i64(),
            observed_at: row["observed_at"].as_i64(),
            status_since: row["status_since"].as_i64(),
            children: row["children"].as_u64().unwrap_or(0),
            workspace: row["workspace"].as_i64(),
        }
    }
}

impl Feed {
    pub fn from_json(view: &Value) -> Feed {
        Feed {
            version: view["version"].as_u64().unwrap_or(0),
            publisher: publisher_of(view),
            rows: view["targets"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .map(Row::from_json)
                .collect(),
        }
    }
}

fn publisher_of(view: &Value) -> Option<ProcessKey> {
    Some(ProcessKey {
        pid: i32::try_from(view["publisher_pid"].as_i64()?).ok()?,
        starttime: view["publisher_started"].as_u64()?,
        boot: u128::from_str_radix(view["publisher_boot"].as_str()?, 16).ok()?,
    })
}

fn read_json(path: &Path) -> io::Result<Value> {
    let bytes = std::fs::read(path)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// The only JSON parse on the consumer side.
pub fn read(path: &Path) -> io::Result<Feed> {
    read_json(path).map(|view| Feed::from_json(&view))
}

pub fn live_owner(feed: &Feed) -> Option<ProcessKey> {
    let claimed = feed.publisher?;
    let key = process::key_for_pid(claimed.pid)?;
    if process::definitely_dead(key) {
        return None;
    }
    (key.starttime == claimed.starttime && key.boot == claimed.boot).then_some(key)
}

#[derive(Debug, Clone, Default)]
pub struct Projects(Value);

impl Projects {
    pub fn load() -> Projects {
        read_json(&crate::names::path())
            .map(Projects)
            .unwrap_or_default()
    }

    pub fn from_json(rules: Value) -> Projects {
        Projects(rules)
    }
}

/// One session ready to draw: names resolved, label and tooltip built.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub selector: String,
    pub label: String,
    pub project: String,
    pub full: String,
    pub task: String,
    pub status: Status,
    pub suspended: bool,
    pub stale: bool,
    pub dim: bool,
    pub focused: bool,
    pub remote: bool,
    pub navigable: bool,
    pub pid: Option<i64>,
    pub cwd: String,
    pub age: i64,
    pub up: i64,
    pub children: u64,
    pub workspace: Option<i64>,
    pub tooltip: String,
}

pub fn cells(feed: &Feed, projects: &Projects, now: i64) -> Vec<Cell> {
    feed.rows
        .iter()
        .filter(|row| !row.nested)
        .map(|row| cell(row, projects, now))
        .collect()
}

fn cell(row: &Row, projects: &Projects, now: i64) -> Cell {
    let (project, full, task) = display_name(row, projects);
    let label = if task.is_empty() {
        project.clone()
    } else if project.is_empty() {
        task.clone()
    } else {
        format!("{project} {task}")
    };
    let suspended = row.suspended || row.status == Status::Suspended;
    let since = row.status_since.or(row.observed_at).unwrap_or(now);
    let status = row.status.name();
    let tooltip = if suspended && row.status != Status::Suspended {
        format!("{label}\n{status} · suspended")
    } else {
        format!("{label}\n{status}")
    };
    Cell {
        selector: row.selector.clone(),
        label,
        project,
        full,
        task,
        status: row.status,
        suspended,
        stale: row.stale,
        dim: suspended || row.stale,
        focused: row.focused,
        remote: row.remote,
        navigable: row.navigable,
        pid: row.pid,
        cwd: row.cwd.clone(),
        age: (now - since).max(0) / 60000,
        up: (now - row.observed_at.unwrap_or(now)).max(0) / 60000,
        children: row.children,
        workspace: row.workspace,
        tooltip,
    }
}

pub fn fallback_name(project: &str, cwd: &str, remote: bool, home: Option<&Path>) -> String {
    let at_home = !remote
        && !cwd.is_empty()
        && home.is_some_and(|home| !home.as_os_str().is_empty() && Path::new(cwd) == home);
    if at_home {
        "~".to_owned()
    } else {
        project.to_owned()
    }
}

pub fn display_name(row: &Row, projects: &Projects) -> (String, String, String) {
    let project = row.project.as_str();
    let cwd = row.cwd.as_str();
    let rule = projects.0["projects"].as_object().and_then(|rules| {
        rules
            .iter()
            .filter(|(key, _)| {
                **key == project
                    || **key == cwd
                    || cwd
                        .strip_prefix(key.as_str())
                        .is_some_and(|tail| tail.starts_with('/'))
            })
            .max_by_key(|(key, _)| key.len())
            .map(|(_, rule)| rule)
    });
    let own = (!cwd.is_empty())
        .then(|| crate::names::lookup(Path::new(cwd)))
        .flatten()
        .unwrap_or_default();
    let readme = (!cwd.is_empty())
        .then(|| crate::readme::find(Path::new(cwd)))
        .flatten()
        .unwrap_or_default();
    let readme_name = readme.canonical.clone().or_else(|| readme.name.clone());
    let home = std::env::var_os("HOME");
    let fallback = fallback_name(project, cwd, row.remote, home.as_deref().map(Path::new));
    let short = own
        .short
        .or_else(|| {
            rule.and_then(|r| r["canonical"].as_str())
                .map(str::to_owned)
        })
        .or_else(|| readme_name.clone())
        .unwrap_or_else(|| fallback.clone());
    let full = own
        .full
        .or_else(|| rule.and_then(|r| r["full"].as_str()).map(str::to_owned))
        .or(readme_name)
        .unwrap_or(fallback);
    let task = if row.title == row.agent || row.title == project {
        String::new()
    } else {
        let mut prefixes: Vec<&str> = vec![&short, &full, project];
        prefixes.extend(readme.name.as_deref());
        prefixes.extend(readme.short.as_deref());
        prefixes.extend(readme.aliases.iter().map(String::as_str));
        task_title(&row.title, &prefixes)
    };
    (short, full, task)
}

fn title_words(s: &str) -> Vec<&str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

pub fn task_title(name: &str, projects: &[&str]) -> String {
    let mut words = title_words(name);
    let mut prefixes: Vec<Vec<&str>> = projects.iter().map(|p| title_words(p)).collect();
    prefixes.sort_by_key(|p| std::cmp::Reverse(p.len()));
    if let Some(prefix) = prefixes.iter().find(|p| {
        !p.is_empty()
            && p.len() <= words.len()
            && p.iter()
                .zip(&words)
                .all(|(a, b)| a.to_lowercase() == b.to_lowercase())
    }) {
        words.drain(..prefix.len());
    }
    words
        .iter()
        .take(5)
        .map(|w| {
            let lower = w.to_lowercase();
            let mut chars = lower.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn fit(labels: &[String], width: f64) -> Vec<String> {
    let lengths: Vec<_> = labels.iter().map(|s| s.chars().count()).collect();
    let mut allowed = lengths.clone();
    let budget =
        (((width - labels.len() as f64 * 24.) / 8.05).max(0.) as usize).max(labels.len() * 3);
    while allowed.iter().sum::<usize>() > budget {
        let Some((index, _)) = allowed
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, n)| **n > 3)
            .max_by_key(|(_, n)| **n)
        else {
            break;
        };
        allowed[index] -= 1;
    }
    labels
        .iter()
        .zip(allowed)
        .zip(lengths)
        .map(|((text, count), original)| {
            if count >= original {
                text.clone()
            } else {
                format!(
                    "{}…",
                    text.chars()
                        .take(count.saturating_sub(1))
                        .collect::<String>()
                )
            }
        })
        .collect()
}

/// What a missing mode file means: the macOS menu bar is too narrow for chips.
#[cfg(target_os = "macos")]
const DEFAULT_MODE: &str = "circles";
#[cfg(not(target_os = "macos"))]
const DEFAULT_MODE: &str = "chips";

pub fn mode() -> io::Result<String> {
    let path = config::state_dir().join("display-mode");
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => DEFAULT_MODE.into(),
        Err(error) => return Err(error),
    };
    if matches!(text.trim(), "chips" | "circles") {
        Ok(text.trim().into())
    } else {
        Err(io::Error::other("display mode must be chips or circles"))
    }
}

pub fn set_mode(requested: &str) -> io::Result<String> {
    let dir = config::state_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let lock = std::fs::File::create(dir.join("display-mode.lock"))?;
    lock.lock()?;
    let next = match requested {
        "chips" => "chips",
        "circles" => "circles",
        "toggle" => {
            if mode()? == "chips" {
                "circles"
            } else {
                "chips"
            }
        }
        _ => {
            return Err(io::Error::other(
                "display mode must be chips, circles, or toggle",
            ));
        }
    };
    config::atomic(&dir.join("display-mode"), format!("{next}\n").as_bytes())?;
    Ok(next.into())
}
