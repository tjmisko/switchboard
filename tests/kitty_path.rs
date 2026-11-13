#![cfg(target_os = "linux")]
mod common;

use switchboard::terminal::{PaneHandle, Terminal};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

// Every test here replaces PATH, so they run one at a time.
static LOCK: Mutex<()> = Mutex::new(());

struct Sandbox {
    dir: PathBuf,
    saved_path: Option<std::ffi::OsString>,
    _guard: MutexGuard<'static, ()>,
}

impl Sandbox {
    fn new() -> Sandbox {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = common::scratch(format!("switchboard-kitty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let saved_path = std::env::var_os("PATH");
        // Safe: LOCK serializes every test in this binary.
        unsafe { std::env::set_var("PATH", &dir) };
        Sandbox {
            dir,
            saved_path,
            _guard: guard,
        }
    }

    fn log(&self) -> PathBuf {
        self.dir.join("argv.log")
    }

    fn script(&self, body: &str, mode: u32) {
        let path = self.dir.join("kitty");
        std::fs::write(&path, format!("#!/bin/sh\nPATH=/usr/bin:/bin\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn fake(&self, stdout: &str) {
        self.script(
            &format!(
                "echo \"kitty $*\" >> {}\ncat <<'EOF'\n{stdout}\nEOF",
                self.log().display()
            ),
            0o755,
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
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

fn handle() -> PaneHandle {
    PaneHandle::Kitty {
        socket: "/run/user/1000/kitty-500".into(),
        window: 3,
    }
}

#[test]
fn should_focus_the_window_by_id_when_activating_with_a_fake() {
    let sb = Sandbox::new();
    sb.fake("[]");
    runtime()
        .block_on(Terminal::Kitty.activate(&handle()))
        .unwrap();
    let log = std::fs::read_to_string(sb.log()).unwrap();
    assert_eq!(
        log.trim(),
        "kitty @ --to unix:/run/user/1000/kitty-500 focus-window --match id:3"
    );
    assert!(Terminal::Kitty.available());
}

#[test]
fn should_report_active_only_when_the_window_is_focused_in_ls() {
    let sb = Sandbox::new();
    sb.fake(r#"[{"tabs":[{"windows":[{"id":3,"is_focused":true}]}]}]"#);
    let rt = runtime();
    assert!(rt.block_on(Terminal::Kitty.is_active(&handle())).unwrap());
    sb.fake(r#"[{"tabs":[{"windows":[{"id":3,"is_focused":false},{"id":4,"is_focused":true}]}]}]"#);
    assert!(!rt.block_on(Terminal::Kitty.is_active(&handle())).unwrap());
}

#[test]
fn should_report_unavailable_when_the_binary_is_missing() {
    let _sb = Sandbox::new();
    assert!(!Terminal::Kitty.available());
}

#[test]
fn should_report_unavailable_when_the_binary_is_not_executable() {
    let sb = Sandbox::new();
    sb.script("exit 0", 0o644);
    assert!(!Terminal::Kitty.available());
}

#[test]
fn should_return_an_error_when_the_command_exceeds_the_timeout() {
    let sb = Sandbox::new();
    sb.script("exec sleep 5", 0o755);
    let rt = runtime();
    let start = Instant::now();
    assert!(rt.block_on(Terminal::Kitty.activate(&handle())).is_err());
    assert!(rt.block_on(Terminal::Kitty.is_active(&handle())).is_err());
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[test]
fn should_return_an_error_when_the_command_exits_nonzero() {
    let sb = Sandbox::new();
    sb.script("exit 1", 0o755);
    let rt = runtime();
    assert!(rt.block_on(Terminal::Kitty.activate(&handle())).is_err());
    assert!(rt.block_on(Terminal::Kitty.is_active(&handle())).is_err());
}

#[test]
fn should_return_an_error_when_ls_output_is_not_json() {
    let sb = Sandbox::new();
    sb.fake("\\xff garbage ][");
    assert!(
        runtime()
            .block_on(Terminal::Kitty.is_active(&handle()))
            .is_err()
    );
}

#[test]
fn should_return_no_panes_without_error_when_no_window_is_a_kitty_window() {
    let _sb = Sandbox::new();
    let panes = runtime().block_on(Terminal::Kitty.panes(&[])).unwrap();
    assert!(panes.is_empty());
}
