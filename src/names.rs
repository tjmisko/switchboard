//! Project names from `projects.json`, which maps a directory to a short and a full name.

use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::SystemTime,
};

const MAX_ENTRIES: usize = 1024;
const MAX_NAME: usize = 128;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Name {
    pub short: Option<String>,
    pub full: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Names(Vec<(PathBuf, Name)>);

fn clean(value: &Value) -> Option<String> {
    let text: String = value
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn collect(
    entries: &mut Vec<(PathBuf, Name)>,
    map: &serde_json::Map<String, Value>,
    short_key: &str,
) {
    for (key, value) in map.iter().take(MAX_ENTRIES.saturating_sub(entries.len())) {
        let path = Path::new(key.trim_end_matches('/'));
        if !path.is_absolute() {
            continue;
        }
        let name = Name {
            short: clean(&value[short_key]),
            full: clean(&value["full"]),
        };
        if name != Name::default() {
            entries.push((path.to_owned(), name));
        }
    }
}

impl Names {
    pub fn parse(bytes: &[u8]) -> Names {
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) else {
            return Names::default();
        };
        let mut entries = Vec::new();
        collect(&mut entries, &map, "short");
        if let Some(wrapped) = map.get("projects").and_then(Value::as_object) {
            collect(&mut entries, wrapped, "canonical");
        }
        Names(entries)
    }

    pub fn resolve(&self, cwd: &Path) -> Option<&Name> {
        self.entry(cwd).map(|(_, name)| name)
    }

    pub fn root(&self, cwd: &Path) -> Option<&Path> {
        self.entry(cwd).map(|(path, _)| path.as_path())
    }

    fn entry(&self, cwd: &Path) -> Option<&(PathBuf, Name)> {
        self.0
            .iter()
            .filter(|(path, _)| cwd.starts_with(path))
            .max_by_key(|(path, _)| path.as_os_str().len())
    }
}

pub fn path() -> PathBuf {
    if let Some(path) = std::env::var_os("SWITCHBOARD_PROJECTS") {
        return path.into();
    }
    crate::config::config_dir().join("projects.json")
}

type Cached = (PathBuf, Option<SystemTime>, Names);

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

pub fn lookup_in(file: &Path, cwd: &Path) -> Option<Name> {
    with_names(file, |names| names.resolve(cwd).cloned())
}

pub fn root_in(file: &Path, cwd: &Path) -> Option<PathBuf> {
    with_names(file, |names| names.root(cwd).map(Path::to_path_buf))
}

fn with_names<T>(file: &Path, pick: impl FnOnce(&Names) -> Option<T>) -> Option<T> {
    let stamp = std::fs::metadata(file).and_then(|m| m.modified()).ok();
    let mut cache = CACHE.lock().ok()?;
    if cache
        .as_ref()
        .is_none_or(|(path, seen, _)| path != file || *seen != stamp)
    {
        let names = match std::fs::metadata(file) {
            Ok(m) if m.is_file() && m.len() <= 1024 * 1024 => std::fs::read(file)
                .map(|bytes| Names::parse(&bytes))
                .unwrap_or_default(),
            _ => Names::default(),
        };
        *cache = Some((file.to_owned(), stamp, names));
    }
    pick(&cache.as_ref()?.2)
}

pub fn lookup(cwd: &Path) -> Option<Name> {
    lookup_in(&path(), cwd)
}
