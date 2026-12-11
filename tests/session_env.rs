// The session environment comes from the systemd user manager, so Linux only.
#![cfg(target_os = "linux")]
mod common;

use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use switchboard::wm::{
    Wm, clear_session_environment, parse_session_environment, unsupported_desktop,
};

static LOCK: Mutex<()> = Mutex::new(());
const VARS: [&str; 10] = [
    "PATH",
    "XDG_RUNTIME_DIR",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
];

struct Sandbox {
    dir: PathBuf,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl Sandbox {
    fn new(case: &str, systemctl: &str) -> Sandbox {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = common::scratch(format!(
            "switchboard-session-env-{}-{case}",
            std::process::id()
        ));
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
    assert_eq!(detect_after("fail", "echo DISPLAY=:9; exit 1", short), None);
    assert_eq!(detect_after("x11", "echo DISPLAY=:42", long), Some(Wm::X11));
}

fn detect_with(case: &str, vars: &[(&str, &str)]) -> (Option<Wm>, Option<String>) {
    let _sandbox = Sandbox::new(case, "exit 1");
    // Safe: the sandbox holds LOCK.
    unsafe {
        for (var, value) in vars {
            std::env::set_var(var, value);
        }
    }
    (Wm::detect(), unsupported_desktop())
}

#[test]
fn should_report_unsupported_when_wayland_display_is_set_and_no_backend_matches() {
    let cosmic = [
        ("DISPLAY", ":0"),
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("XDG_CURRENT_DESKTOP", "COSMIC"),
    ];
    assert_eq!(
        detect_with("wayland", &cosmic),
        (None, Some("COSMIC on Wayland".into()))
    );
    assert_eq!(
        detect_with("wayland-unnamed", &cosmic[..2]),
        (None, Some("this desktop on Wayland".into()))
    );
}

#[test]
fn should_report_unsupported_when_the_session_type_is_wayland() {
    let vars = [
        ("DISPLAY", ":0"),
        ("XDG_SESSION_TYPE", "wayland"),
        ("XDG_CURRENT_DESKTOP", "COSMIC"),
    ];
    assert_eq!(
        detect_with("session-type", &vars),
        (None, Some("COSMIC on Wayland".into()))
    );
}

#[test]
fn should_choose_x11_when_only_display_is_set() {
    assert_eq!(
        detect_with("display", &[("DISPLAY", ":0")]),
        (Some(Wm::X11), None)
    );
    let x11 = [
        ("DISPLAY", ":0"),
        ("XDG_SESSION_TYPE", "x11"),
        ("XDG_CURRENT_DESKTOP", "GNOME"),
    ];
    assert_eq!(detect_with("x11-session", &x11), (Some(Wm::X11), None));
}

#[test]
fn should_keep_a_supported_wayland_desktop_when_wayland_display_is_set() {
    let sway = [
        ("SWAYSOCK", "/run/user/1000/sway.sock"),
        ("WAYLAND_DISPLAY", "wayland-1"),
    ];
    assert_eq!(detect_with("sway", &sway), (Some(Wm::I3), None));
    let sandbox = Sandbox::new("niri", "exit 1");
    let socket = sandbox.dir.join("niri.wayland-1.42.sock");
    std::fs::write(&socket, b"").unwrap();
    // Safe: the sandbox holds LOCK.
    unsafe {
        std::env::set_var("NIRI_SOCKET", &socket);
        std::env::set_var("WAYLAND_DISPLAY", "wayland-1");
        std::env::set_var("XDG_CURRENT_DESKTOP", "niri");
    }
    assert_eq!(
        (Wm::detect(), unsupported_desktop()),
        (Some(Wm::Niri), None)
    );
}

#[test]
fn should_keep_the_niri_socket_when_parsing_the_manager_environment() {
    let text = "NIRI_SOCKET=/run/user/1000/niri.sock\nNIRI_OTHER=x\n";
    assert_eq!(
        parse_session_environment(text),
        [(
            "NIRI_SOCKET".to_string(),
            "/run/user/1000/niri.sock".to_string()
        )]
    );
}

#[test]
fn should_report_unsupported_when_the_manager_environment_names_a_wayland_session() {
    let _sandbox = Sandbox::new(
        "imported",
        "echo DISPLAY=:42; echo WAYLAND_DISPLAY=wayland-0",
    );
    let found = runtime().block_on(run_watcher_and_detect(Duration::from_secs(1)));
    assert_eq!(switchboard::wm::session_var("DISPLAY"), Some(":42".into()));
    assert_eq!(found, None);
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
        let wm =
            tokio::time::timeout(Duration::from_secs(3), found.wait_for(Option::is_some)).await;
        task.abort();
        (*wm.unwrap().unwrap()).unwrap()
    });
    assert_eq!(found, Wm::X11);
    assert_eq!(
        found.focus_strategy(),
        switchboard::nav::focus::FocusStrategy::ExactWindowUnreported
    );
}

#[test]
fn should_detect_kwin_when_plasma_runs_on_wayland() {
    let by_type = [
        ("DISPLAY", ":0"),
        ("XDG_SESSION_TYPE", "wayland"),
        ("XDG_CURRENT_DESKTOP", "KDE"),
    ];
    assert_eq!(
        detect_with("kde-session-type", &by_type),
        (Some(Wm::Kwin), None)
    );
    let by_display = [
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("XDG_CURRENT_DESKTOP", "Custom:kde"),
    ];
    assert_eq!(
        detect_with("kde-display", &by_display),
        (Some(Wm::Kwin), None)
    );
}

#[test]
fn should_report_kwin_in_capabilities_when_plasma_runs_on_wayland() {
    let _sandbox = Sandbox::new("kde-capabilities", "exit 1");
    // Safe: the sandbox holds LOCK.
    unsafe {
        std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
        std::env::set_var("XDG_CURRENT_DESKTOP", "KDE");
    }
    assert_eq!(switchboard::feed::capabilities()["wm"], "kwin");
    assert_eq!(Wm::Kwin.name(), "kwin");
    assert_eq!(
        Wm::Kwin.focus_strategy(),
        switchboard::nav::focus::FocusStrategy::ExactWindowUnreported
    );
}

#[test]
fn should_keep_x11_when_plasma_runs_on_x11() {
    let vars = [
        ("DISPLAY", ":0"),
        ("XDG_SESSION_TYPE", "x11"),
        ("XDG_CURRENT_DESKTOP", "KDE"),
    ];
    assert_eq!(detect_with("kde-x11", &vars), (Some(Wm::X11), None));
}

#[test]
fn should_not_detect_kwin_when_the_desktop_only_contains_kde_in_a_longer_name() {
    let vars = [
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("XDG_CURRENT_DESKTOP", "NotKDE"),
    ];
    assert_eq!(
        detect_with("kde-lookalike", &vars),
        (None, Some("NotKDE on Wayland".into()))
    );
}

#[test]
fn should_detect_kwin_when_the_manager_environment_names_plasma_on_wayland() {
    let _sandbox = Sandbox::new(
        "kde-imported",
        "echo WAYLAND_DISPLAY=wayland-0; echo XDG_CURRENT_DESKTOP=KDE",
    );
    let found = runtime().block_on(run_watcher_and_detect(Duration::from_secs(3)));
    assert_eq!(found, Some(Wm::Kwin));
}

#[test]
fn should_name_the_desktop_from_the_manager_environment_when_reporting_it_unsupported() {
    let _sandbox = Sandbox::new(
        "cosmic-imported",
        "echo WAYLAND_DISPLAY=wayland-0; echo XDG_CURRENT_DESKTOP=COSMIC",
    );
    let found = runtime().block_on(run_watcher_and_detect(Duration::from_millis(400)));
    assert_eq!(found, None);
    assert_eq!(unsupported_desktop(), Some("COSMIC on Wayland".into()));
}

#[test]
fn should_detect_gnome_when_the_manager_environment_names_a_gnome_wayland_session() {
    let _sandbox = Sandbox::new(
        "imported-gnome",
        "echo WAYLAND_DISPLAY=wayland-0; echo XDG_CURRENT_DESKTOP=ubuntu:GNOME",
    );
    let found = runtime().block_on(run_watcher_and_detect(Duration::from_secs(3)));
    assert_eq!(found, Some(Wm::Gnome));
    assert_eq!(unsupported_desktop(), None);
}
