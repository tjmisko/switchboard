#![cfg(target_os = "linux")]
mod common;

use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
};
use switchboard::wm::{Wm, hyprland_instance};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

// Every test here sets the runtime directory variables, so they run one at a time.
static LOCK: Mutex<()> = Mutex::new(());
static NEXT: AtomicU32 = AtomicU32::new(0);

const VARS: [&str; 6] = [
    "XDG_RUNTIME_DIR",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
    "DISPLAY",
];

struct Env {
    dir: PathBuf,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl Env {
    fn new() -> Env {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = common::scratch(format!(
            "switchboard-hypr-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("hypr")).unwrap();
        let saved = VARS.iter().map(|v| (*v, std::env::var_os(v))).collect();
        // Safe: LOCK serializes every test in this binary.
        unsafe {
            for var in VARS {
                std::env::remove_var(var);
            }
            std::env::set_var("XDG_RUNTIME_DIR", &dir);
        }
        Env {
            dir,
            saved,
            _guard: guard,
        }
    }

    fn instance(&self, name: &str, pid: i32) -> PathBuf {
        let dir = self.dir.join("hypr").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hyprland.lock"), format!("{pid}\nwayland-1\n")).unwrap();
        dir
    }

    fn set(&self, var: &str, value: &str) {
        // Safe: LOCK is held for the life of Env.
        unsafe { std::env::set_var(var, value) };
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        // Safe: LOCK is still held until this struct finishes dropping.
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

// Serves one request per connection, answering from `replies` in order.
fn serve(
    rt: &tokio::runtime::Runtime,
    path: &Path,
    replies: Vec<&'static [u8]>,
) -> std::sync::Arc<Mutex<Vec<String>>> {
    serve_with(rt, path, replies, false)
}

fn serve_with(
    rt: &tokio::runtime::Runtime,
    path: &Path,
    replies: Vec<&'static [u8]>,
    hang: bool,
) -> std::sync::Arc<Mutex<Vec<String>>> {
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(path).unwrap()
    };
    let log = seen.clone();
    rt.spawn(async move {
        let mut replies = replies.into_iter();
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 4096];
            let Ok(n) = stream.read(&mut buf).await else {
                continue;
            };
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..n]).into());
            if hang {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                continue;
            }
            let _ = stream.write_all(replies.next().unwrap_or(b"")).await;
        }
    });
    seen
}

const DEAD_PID: i32 = 4_194_303;

#[test]
fn should_focus_through_the_request_socket_when_eval_is_accepted() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    let seen = serve(&rt, &dir.join(".socket.sock"), vec![b"ok"]);
    rt.block_on(Wm::Hyprland.focus("0xabc")).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        vec![r#"eval hl.dispatch(hl.dsp.focus({ window = "address:0xabc" }))"#.to_string()]
    );
}

#[test]
fn should_fall_back_to_the_legacy_dispatcher_when_eval_is_rejected() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    let seen = serve(
        &rt,
        &dir.join(".socket.sock"),
        vec![b"unknown request", b"ok"],
    );
    rt.block_on(Wm::Hyprland.focus("0xabc")).unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1], "dispatch focuswindow address:0xabc");
}

#[test]
fn should_fail_when_both_dispatchers_reject_the_focus() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    serve(
        &rt,
        &dir.join(".socket.sock"),
        vec![b"error: lua", b"Invalid dispatcher"],
    );
    assert!(rt.block_on(Wm::Hyprland.focus("0xabc")).is_err());
}

#[test]
fn should_reject_a_malformed_address_before_contacting_the_compositor() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    let seen = serve(&rt, &dir.join(".socket.sock"), vec![b"ok"]);
    assert!(rt.block_on(Wm::Hyprland.focus("0xabc; rm")).is_err());
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn should_parse_the_active_address_from_the_request_socket() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    let seen = serve(
        &rt,
        &dir.join(".socket.sock"),
        vec![br#"{"address":"0xfeed","title":"t"}"#],
    );
    let address = rt.block_on(Wm::Hyprland.active_address()).unwrap();
    assert_eq!(address.as_deref(), Some("0xfeed"));
    assert_eq!(*seen.lock().unwrap(), vec!["j/activewindow".to_string()]);
}

#[test]
fn should_list_windows_from_the_request_socket() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    let seen = serve(
        &rt,
        &dir.join(".socket.sock"),
        vec![
            br#"[{"address":"0x1","pid":7,"mapped":true,"class":"wezterm","title":"x","workspace":{"id":2},"at":[0,0],"focusHistoryID":0}]"#,
            br#"{"address":"0x1","title":"x"}"#,
        ],
    );
    let windows = rt.block_on(Wm::Hyprland.windows()).unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].address, "0x1");
    assert!(windows[0].focused);
    assert_eq!(
        *seen.lock().unwrap(),
        vec!["j/clients".to_string(), "j/activewindow".to_string()]
    );
}

const TWO_CLIENTS: &[u8] = br#"[
    {"address":"0x1","pid":7,"mapped":true,"class":"wezterm","title":"x","workspace":{"id":2},"at":[0,0],"focusHistoryID":0},
    {"address":"0x2","pid":8,"mapped":true,"class":"wezterm","title":"y","workspace":{"id":3},"at":[0,0],"focusHistoryID":1}
]"#;

fn listed_windows(active_reply: &'static [u8]) -> Vec<(String, bool)> {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    serve(
        &rt,
        &dir.join(".socket.sock"),
        vec![TWO_CLIENTS, active_reply],
    );
    let windows = rt.block_on(Wm::Hyprland.windows()).unwrap();
    windows
        .into_iter()
        .map(|w| (w.address, w.focused))
        .collect()
}

#[test]
fn should_mark_no_window_focused_when_the_active_workspace_is_empty() {
    assert_eq!(
        listed_windows(b"{}"),
        vec![("0x1".into(), false), ("0x2".into(), false)]
    );
}

#[test]
fn should_mark_the_active_window_focused_when_focus_history_disagrees() {
    assert_eq!(
        listed_windows(br#"{"address":"0x2","title":"y"}"#),
        vec![("0x1".into(), false), ("0x2".into(), true)]
    );
}

#[test]
fn should_keep_focus_history_when_the_active_window_request_fails() {
    assert_eq!(
        listed_windows(b"not json"),
        vec![("0x1".into(), true), ("0x2".into(), false)]
    );
}

#[test]
fn should_pick_the_instance_whose_lock_names_a_live_pid_when_the_environment_is_unset() {
    let env = Env::new();
    let dead = env.instance("old", DEAD_PID);
    let live = env.instance("new", std::process::id() as i32);
    std::fs::write(dead.join(".socket.sock"), b"").unwrap();
    std::fs::write(live.join(".socket.sock"), b"").unwrap();
    assert_eq!(hyprland_instance().as_deref(), Some(live.as_path()));
    assert_eq!(Wm::detect(), Some(Wm::Hyprland));
}

#[test]
fn should_find_no_instance_when_every_lock_names_a_dead_pid() {
    let env = Env::new();
    let dead = env.instance("old", DEAD_PID);
    std::fs::write(dead.join(".socket.sock"), b"").unwrap();
    assert_eq!(hyprland_instance(), None);
    assert_ne!(Wm::detect(), Some(Wm::Hyprland));
}

#[test]
fn should_prefer_the_environment_signature_when_its_socket_exists() {
    let env = Env::new();
    let other = env.instance("other", std::process::id() as i32);
    let named = env.instance("named", DEAD_PID);
    std::fs::write(other.join(".socket.sock"), b"").unwrap();
    std::fs::write(named.join(".socket.sock"), b"").unwrap();
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "named");
    assert_eq!(hyprland_instance().as_deref(), Some(named.as_path()));
}

#[test]
fn should_fall_back_to_scanning_when_the_environment_names_a_missing_instance() {
    let env = Env::new();
    let live = env.instance("new", std::process::id() as i32);
    std::fs::write(live.join(".socket.sock"), b"").unwrap();
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "gone");
    assert_eq!(hyprland_instance().as_deref(), Some(live.as_path()));
}

#[test]
fn should_time_out_when_the_compositor_hangs() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    serve_with(&rt, &dir.join(".socket.sock"), vec![], true);
    let start = std::time::Instant::now();
    assert!(rt.block_on(Wm::Hyprland.focus("0xabc")).is_err());
    assert!(rt.block_on(Wm::Hyprland.windows()).is_err());
    assert!(start.elapsed() < std::time::Duration::from_secs(4));
}

#[test]
fn should_fail_when_the_reply_is_not_json() {
    let env = Env::new();
    let dir = env.instance("sig", std::process::id() as i32);
    env.set("HYPRLAND_INSTANCE_SIGNATURE", "sig");
    let rt = runtime();
    serve(
        &rt,
        &dir.join(".socket.sock"),
        vec![b"this is \\u not { json", b"nor this"],
    );
    assert!(rt.block_on(Wm::Hyprland.windows()).is_err());
    assert!(rt.block_on(Wm::Hyprland.active_address()).is_err());
}

#[test]
fn should_fail_when_no_instance_exists() {
    let _env = Env::new();
    let rt = runtime();
    assert!(rt.block_on(Wm::Hyprland.windows()).is_err());
    assert!(rt.block_on(Wm::Hyprland.focus("0xabc")).is_err());
    assert!(!Wm::Hyprland.available());
}
