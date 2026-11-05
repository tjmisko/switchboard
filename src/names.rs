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

impl Names {
    pub fn parse(bytes: &[u8]) -> Names {
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(bytes) else {
            return Names::default();
        };
        let mut entries = Vec::new();
        for (key, value) in map.iter().take(MAX_ENTRIES) {
            let path = Path::new(key.trim_end_matches('/'));
            if !path.is_absolute() {
                continue;
            }
            let name = Name {
                short: clean(&value["short"]),
                full: clean(&value["full"]),
            };
            if name != Name::default() {
                entries.push((path.to_owned(), name));
            }
        }
        Names(entries)
    }

    pub fn resolve(&self, cwd: &Path) -> Option<&Name> {
        self.0
            .iter()
            .filter(|(path, _)| cwd.starts_with(path))
            .max_by_key(|(path, _)| path.as_os_str().len())
            .map(|(_, name)| name)
    }
}

pub fn path() -> PathBuf {
    if let Some(path) = std::env::var_os("SWITCHBOARD_PROJECTS") {
        return path.into();
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"))
        .join("switchboard/projects.json")
}

type Cached = (PathBuf, Option<SystemTime>, Names);

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

pub fn lookup_in(file: &Path, cwd: &Path) -> Option<Name> {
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
    cache.as_ref()?.2.resolve(cwd).cloned()
}

pub fn lookup(cwd: &Path) -> Option<Name> {
    lookup_in(&path(), cwd)
}
