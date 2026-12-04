#![cfg(target_os = "linux")]
mod common;

use switchboard::{mux::herdr, terminal::Terminal};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};

// Every test here replaces PATH, so they run one at a time. Nothing else
// lives in this binary, so no other thread spawns processes meanwhile.
static LOCK: Mutex<()> = Mutex::new(());
static NEXT: AtomicU32 = AtomicU32::new(0);

struct Sandbox {
    dir: PathBuf,
    saved_path: Option<std::ffi::OsString>,
    running: Vec<Child>,
    _guard: MutexGuard<'static, ()>,
}

impl Sandbox {
    fn new() -> Sandbox {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = common::scratch(format!(
            "switchboard-herdr-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let saved_path = std::env::var_os("PATH");
        // Safe: LOCK serializes every test in this binary.
        unsafe { std::env::set_var("PATH", &dir) };
        Sandbox {
            dir,
            saved_path,
            running: Vec::new(),
            _guard: guard,
        }
    }

    fn script(&self, name: &str, body: &str, mode: u32) {
        let path = self.dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\nPATH=/usr/bin:/bin\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    // A script's comm is its file name on Linux, so this process reads as herdr.
    fn run_fake_herdr(&mut self) {
        self.script("herdr", "read line", 0o755);
        let child = Command::new(self.dir.join("herdr"))
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        self.running.push(child);
        std::thread::sleep(Duration::from_millis(200));
        switchboard::sys::processes();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for child in &mut self.running {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Safe: LOCK is still held until this struct finishes dropping.
        unsafe {
            match &self.saved_path {
                Some(v) => std::env::set_var("PATH", v),
                None => std::env::remove_var("PATH"),
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn should_report_unavailable_when_the_herdr_binary_is_missing() {
    let _sb = Sandbox::new();
    assert!(!Terminal::Herdr.available());
}

#[test]
fn should_report_unavailable_when_the_herdr_binary_is_not_executable() {
    let sb = Sandbox::new();
    sb.script("herdr", "exit 0", 0o644);
    assert!(!Terminal::Herdr.available());
}

#[test]
fn should_report_unavailable_when_no_herdr_process_is_running() {
    let sb = Sandbox::new();
    sb.script("herdr", "exit 0", 0o755);
    if herdr::running() {
        return;
    }
    assert!(!Terminal::Herdr.available());
}

#[cfg(target_os = "linux")]
#[test]
fn should_report_available_when_a_herdr_process_is_running() {
    let mut sb = Sandbox::new();
    sb.run_fake_herdr();
    assert!(Terminal::Herdr.available());
}

#[test]
fn should_return_no_panes_without_error_when_no_herdr_process_is_running() {
    let _sb = Sandbox::new();
    if herdr::running() {
        return;
    }
    let rt = runtime();
    let scan = rt.block_on(herdr::scan()).unwrap();
    assert!(scan.panes.is_empty());
    assert!(scan.status.is_empty());
    assert!(rt.block_on(Terminal::Herdr.panes(&[])).unwrap().is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn should_return_an_error_when_the_socket_table_command_is_missing() {
    let mut sb = Sandbox::new();
    sb.run_fake_herdr();
    let rt = runtime();
    assert!(rt.block_on(herdr::scan()).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn should_return_an_error_when_the_socket_table_command_exceeds_the_timeout() {
    let mut sb = Sandbox::new();
    sb.script("ss", "exec sleep 5", 0o755);
    sb.run_fake_herdr();
    let rt = runtime();
    let start = std::time::Instant::now();
    assert!(rt.block_on(herdr::scan()).is_err());
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[test]
fn should_return_no_panes_when_the_socket_table_has_no_herdr_server() {
    let mut sb = Sandbox::new();
    sb.script("ss", "echo 'garbage \\u {'", 0o755);
    sb.run_fake_herdr();
    let rt = runtime();
    let scan = rt.block_on(herdr::scan()).unwrap();
    assert!(scan.panes.is_empty());
}
