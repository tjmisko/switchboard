#![allow(dead_code)]

use std::{
    ffi::{OsStr, OsString},
    sync::{Mutex, MutexGuard},
};

static LOCK: Mutex<()> = Mutex::new(());

// Holds LOCK for every env change in a test binary and restores the old values on drop.
pub struct Env {
    saved: Vec<(OsString, Option<OsString>)>,
    _lock: MutexGuard<'static, ()>,
}

pub fn lock() -> Env {
    let lock = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    Env {
        saved: Vec::new(),
        _lock: lock,
    }
}

impl Env {
    // Safety: until this Env drops, no other thread may read the environment except through std.
    pub unsafe fn set(&mut self, key: &str, value: impl AsRef<OsStr>) {
        self.save(key);
        // SAFETY: the caller upholds the contract above, and LOCK keeps other Envs from writing.
        unsafe { std::env::set_var(key, value) };
    }

    // Safety: as for `set`.
    pub unsafe fn remove(&mut self, key: &str) {
        self.save(key);
        // SAFETY: the caller upholds the contract on `set`, and LOCK keeps other Envs from writing.
        unsafe { std::env::remove_var(key) };
    }

    fn save(&mut self, key: &str) {
        if self.saved.iter().any(|(saved, _)| saved == key) {
            return;
        }
        self.saved.push((key.into(), std::env::var_os(key)));
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        for (key, value) in self.saved.drain(..).rev() {
            // SAFETY: the caller of `set` or `remove` promised the contract until this drop, and
            // `_lock` drops after this body, so LOCK is still held.
            unsafe {
                match value {
                    Some(value) => std::env::set_var(&key, value),
                    None => std::env::remove_var(&key),
                }
            }
        }
    }
}
