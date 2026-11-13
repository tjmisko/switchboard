// The session environment comes from the systemd user manager, so Linux only.
#![cfg(target_os = "linux")]
mod common;


use switchboard::wm::{Wm, clear_session_environment, parse_session_environment};
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

static LOCK: Mutex<()> = Mutex::new(());
const VARS: [&str; 5] = [
    "PATH",
    "XDG_RUNTIME_DIR",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
];

struct Sandbox {
    dir: PathBuf,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl Sandbox {
    fn new(case: &str, systemctl: &str) -> Sandbox {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir =
            common::scratch(format!("switchboard-session-env-{}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("systemctl");
        std::fs::write(&script, format!("#!/bin/sh\n{systemctl}\n")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let saved = VARS.iter().map(|v| (*v, std::env::var_os(v))).collect();
        // Safe: LOCK serializes every test in this binary.
        unsafe {
            for var in VARS {
                std::env::remove_var(var);
            }
            std::env::remove_var("DISPLAY");
            std::env::set_var("PATH", &dir);
            std::env::set_var("XDG_RUNTIME_DIR", &dir);
        }
        clear_session_environment();
        Sandbox {
            dir,
            saved,
            _guard: guard,
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // Safe: LOCK is held until this struct finishes dropping.
        unsafe {
            for (var, value) in &self.saved {
                match value {
                    Some(v) => std::env::set_var(var, v),
                    None => std::env::remove_var(var),
                }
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

async fn detect_within(wait: Duration) -> Option<Wm> {
    let start = Instant::now();
    while start.elapsed() < wait {
        if Wm::detect().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Wm::detect()
}

async fn run_watcher_and_detect(wait: Duration) -> Option<Wm> {
    let changed = Arc::new(tokio::sync::Notify::new());
    let (active, _rx) = tokio::sync::watch::channel(None);
    let (desktop, _found) = tokio::sync::watch::channel(None);
    let task = tokio::spawn(switchboard::wm::watch_layout(changed, active, desktop));
    let wm = detect_within(wait).await;
    task.abort();
    wm
}

#[test]
fn should_keep_only_session_variables_when_parsing_the_manager_environment() {
    let text = "PATH=/usr/bin\nDISPLAY=:1\nSWAYSOCK=/run/sway.sock\nEMPTY\nI3SOCK=\nLANG=C\n";
    assert_eq!(
        parse_session_environment(text),
        vec![
            ("DISPLAY".to_string(), ":1".to_string()),
            ("SWAYSOCK".to_string(), "/run/sway.sock".to_string()),
        ]
    );
}

#[test]
fn should_keep_the_value_when_it_contains_an_equals_sign() {
    let parsed = parse_session_environment("DISPLAY=:1=x\n");
    assert_eq!(parsed, vec![("DISPLAY".to_string(), ":1=x".to_string())]);
}

#[test]
fn should_return_nothing_when_the_manager_environment_is_garbage() {
    assert!(parse_session_environment("\0\n===\nno-equals").is_empty());
}

fn detect_after(case: &str, systemctl: &str, wait: Duration) -> Option<Wm> {
    let _sandbox = Sandbox::new(case, systemctl);
    runtime().block_on(run_watcher_and_detect(wait))
}

#[test]
fn should_follow_the_manager_environment_when_the_session_appears_after_the_daemon_started() {
    let short = Duration::from_millis(400);
    let long = Duration::from_secs(3);
    assert_eq!(detect_after("none", "echo PATH=/usr/bin", short), None);
    assert_eq!(
        detect_after("fail", "echo DISPLAY=:9; exit 1", short),
        None
    );
    assert_eq!(detect_after("x11", "echo DISPLAY=:42", long), Some(Wm::X11));
}

#[test]
fn should_use_the_strategy_of_the_desktop_that_appears_after_the_daemon_starts() {
    let _sandbox = Sandbox::new("strategy", "echo DISPLAY=:42");
    let found = runtime().block_on(async {
        let changed = Arc::new(tokio::sync::Notify::new());
        let (active, _rx) = tokio::sync::watch::channel(None);
        let (desktop, mut found) = tokio::sync::watch::channel(None);
        assert!(found.borrow().is_none());
        let task = tokio::spawn(switchboard::wm::watch_layout(changed, active, desktop));
        let wm = tokio::time::timeout(Duration::from_secs(3), found.wait_for(Option::is_some)).await;
        task.abort();
        (*wm.unwrap().unwrap()).unwrap()
    });
    assert_eq!(found, Wm::X11);
    assert_eq!(found.focus_strategy(), switchboard::nav::focus::FocusStrategy::ExactWindowUnreported);
}
