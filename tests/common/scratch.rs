#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    sync::{Mutex, Once},
};

static PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
static HOOK: Once = Once::new();

// SAFETY: this matches the declaration in <stdlib.h>.
unsafe extern "C" {
    fn atexit(callback: extern "C" fn()) -> i32;
}

extern "C" fn remove_all() {
    let paths = match PATHS.lock() {
        Ok(paths) => paths,
        Err(poisoned) => poisoned.into_inner(),
    };
    for path in paths.iter() {
        if std::fs::remove_dir_all(path).is_err() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn scratch(name: impl AsRef<Path>) -> PathBuf {
    let path = std::env::temp_dir().join(name);
    HOOK.call_once(|| {
        // SAFETY: `remove_all` takes no arguments and lives for the whole program; `HOOK` registers it once.
        unsafe { atexit(remove_all) };
    });
    let mut paths = match PATHS.lock() {
        Ok(paths) => paths,
        Err(poisoned) => poisoned.into_inner(),
    };
    paths.push(path.clone());
    path
}

pub fn scratch_dir(name: impl AsRef<Path>) -> PathBuf {
    let path = scratch(name);
    std::fs::create_dir_all(&path).unwrap();
    path
}

pub fn scratch_parent() -> PathBuf {
    std::env::temp_dir()
}
