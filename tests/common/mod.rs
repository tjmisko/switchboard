#![allow(dead_code, unused_imports)]

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub mod env;
pub mod imports;
mod scratch;
#[cfg(unix)]
mod unix;
pub use scratch::{scratch, scratch_dir, scratch_parent};
#[cfg(unix)]
pub use unix::*;

static DEFAULT_CONFIG: std::sync::Once = std::sync::Once::new();

// Points SWITCHBOARD_CONFIG at an empty file so a test never reads the user's config.
pub fn default_config() {
    DEFAULT_CONFIG.call_once(|| {
        let path = scratch(format!("switchboard-default-{}.config", std::process::id()));
        std::fs::write(&path, "").unwrap();
        // SAFETY: Once holds every other caller until this returns, and the binary reads
        // the environment only through std, which serializes with set_var.
        unsafe { std::env::set_var("SWITCHBOARD_CONFIG", &path) };
    });
}

pub fn temp(name: &str) -> PathBuf {
    let dir = scratch(format!("switchboard-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn within(limit: Duration, mut ready: impl FnMut() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < limit, "not ready within {limit:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn path_of(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}
