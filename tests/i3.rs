#![cfg(target_os = "linux")]
mod common;

use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use switchboard::{
    route::WindowHint,
    route::join,
    terminal::parse_wezterm_panes,
    wm::{Wm, parse_i3_windows},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
};

// Every test here sets the IPC socket variables, so they run one at a time.
static LOCK: Mutex<()> = Mutex::new(());
static NEXT: AtomicU32 = AtomicU32::new(0);

const VARS: [&str; 6] = [
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "DISPLAY",
    "XDG_RUNTIME_DIR",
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
            "switchboard-i3-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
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

    fn socket(&self) -> PathBuf {
        self.dir.join("ipc.sock")
    }

    fn set(&self, var: &str, value: &Path) {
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

fn fixture(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn frame(kind: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = b"i3-ipc".to_vec();
    out.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(payload);
    out
}

// Serves one request per connection. Returns (type, payload) of each request.
fn serve(
    rt: &tokio::runtime::Runtime,
    path: &Path,
    reply: Vec<u8>,
    hang: bool,
) -> std::sync::Arc<Mutex<Vec<(u32, String)>>> {
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(path).unwrap()
    };
    let log = seen.clone();
    rt.spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut header = [0u8; 14];
            if stream.read_exact(&mut header).await.is_err() {
                continue;
            }
            let len = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
            let kind = u32::from_ne_bytes(header[10..14].try_into().unwrap());
            let mut payload = vec![0u8; len];
            let _ = stream.read_exact(&mut payload).await;
            log.lock()
                .unwrap()
                .push((kind, String::from_utf8_lossy(&payload).into()));
            if hang {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
            let _ = stream.write_all(&reply).await;
        }
    });
    seen
}

#[test]
fn should_parse_windows_when_given_an_i3_tree() {
    let windows = parse_i3_windows(&fixture("i3/tree.json"));
    assert_eq!(windows.len(), 6);
    let by = |id: &str| windows.iter().find(|w| w.address == id).unwrap();
    assert_eq!(by("10").workspace, 1);
    assert_eq!(by("10").at, (0, 20));
    assert_eq!(by("10").class, "wezterm");
    assert_eq!(by("10").pid, 0);
    assert!(by("11").focused);
    assert_eq!(windows.iter().filter(|w| w.focused).count(), 1);
    assert_eq!(by("16").workspace, 2);
}

#[test]
fn should_count_floating_windows_when_they_sit_under_a_workspace() {
    let windows = parse_i3_windows(&fixture("i3/tree.json"));
    let popup = windows.iter().find(|w| w.address == "12").unwrap();
    assert_eq!(popup.workspace, 1);
    assert_eq!(popup.at, (300, 200));
}

#[test]
fn should_mark_the_workspace_special_when_the_window_is_in_the_scratchpad() {
    let windows = parse_i3_windows(&fixture("i3/tree.json"));
    let scratch = windows.iter().find(|w| w.address == "5").unwrap();
    assert_eq!(scratch.workspace, -99);
}

#[test]
fn should_report_unknown_workspace_when_the_workspace_has_no_number() {
    let windows = parse_i3_windows(&fixture("i3/tree.json"));
    let web = windows.iter().find(|w| w.address == "14").unwrap();
    assert_eq!(web.workspace, 0);
}

#[test]
fn should_not_return_containers_when_parsing_an_i3_tree() {
    let windows = parse_i3_windows(&fixture("i3/tree.json"));
    assert!(
        windows
            .iter()
            .all(|w| !["1", "2", "3", "6", "7", "8", "9"].contains(&w.address.as_str()))
    );
}

#[test]
fn should_read_pid_and_app_id_when_given_a_sway_tree() {
    let windows = parse_i3_windows(&fixture("i3/sway_tree.json"));
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].pid, 2000);
    assert_eq!(windows[0].class, "foot");
    assert!(windows[0].focused);
    assert_eq!(windows[1].workspace, 3);
}

#[test]
fn should_return_no_windows_when_the_i3_tree_is_malformed() {
    for bad in [
        json!(null),
        json!({}),
        json!("x"),
        json!([1, null]),
        json!({"nodes": 3}),
    ] {
        assert!(parse_i3_windows(&bad).is_empty());
    }
}

#[test]
fn should_route_by_pid_when_a_sway_window_has_a_unique_pid() {
    let windows = parse_i3_windows(&fixture("i3/sway_tree.json"));
    let mut panes = parse_wezterm_panes(
        &json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]),
        None,
        None,
        None,
    );
    panes[0].window = WindowHint::Pid(2001);
    let routes = join(&panes, &windows);
    assert_eq!(routes.values().next().unwrap().window.address, "21");
    panes[0].window = WindowHint::Pid(1);
    assert!(join(&panes, &windows).is_empty());
}

#[test]
fn should_route_by_title_marker_when_an_i3_window_has_no_pid() {
    let windows = parse_i3_windows(&fixture("i3/tree.json"));
    let mut panes = parse_wezterm_panes(
        &json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]),
        None,
        None,
        None,
    );
    panes[0].window = WindowHint::Marker(switchboard::route::Marker {
        gui: Some(2448536),
        window: Some(0),
    });
    let routes = join(&panes, &windows);
    assert_eq!(routes.values().next().unwrap().window.address, "10");
}

#[test]
fn should_detect_i3_when_only_a_socket_variable_is_set() {
    let env = Env::new();
    assert_ne!(Wm::detect(), Some(Wm::I3));
    env.set("I3SOCK", &env.socket());
    assert_eq!(Wm::detect(), Some(Wm::I3));
}

#[test]
fn should_prefer_hyprland_when_both_signatures_are_set() {
    let env = Env::new();
    env.set("SWAYSOCK", &env.socket());
    env.set("HYPRLAND_INSTANCE_SIGNATURE", Path::new("sig"));
    assert_eq!(Wm::detect(), Some(Wm::Hyprland));
}

#[test]
fn should_report_unavailable_when_the_i3_socket_is_missing() {
    let env = Env::new();
    assert!(!Wm::I3.available());
    env.set("SWAYSOCK", &env.socket());
    assert!(!Wm::I3.available());
    let rt = runtime();
    assert!(rt.block_on(Wm::I3.windows()).is_err());
}

#[test]
fn should_read_windows_and_active_address_when_the_server_replies_with_a_tree() {
    let env = Env::new();
    let rt = runtime();
    let body =
        std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/i3/tree.json"))
            .unwrap();
    let seen = serve(&rt, &env.socket(), frame(4, &body), false);
    env.set("SWAYSOCK", &env.socket());
    assert!(Wm::I3.available());
    assert_eq!(rt.block_on(Wm::I3.windows()).unwrap().len(), 6);
    assert_eq!(
        rt.block_on(Wm::I3.active_address()).unwrap().as_deref(),
        Some("11")
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen.iter()
            .all(|(kind, payload)| *kind == 4 && payload.is_empty())
    );
}

#[test]
fn should_send_a_con_id_command_when_focusing_an_i3_window() {
    let env = Env::new();
    let rt = runtime();
    let seen = serve(
        &rt,
        &env.socket(),
        frame(0, br#"[{"success":true}]"#),
        false,
    );
    env.set("I3SOCK", &env.socket());
    rt.block_on(Wm::I3.focus("11")).unwrap();
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [(0, "[con_id=11] focus".to_string())]
    );
}

#[test]
fn should_return_an_error_when_the_server_reports_a_failed_focus() {
    let env = Env::new();
    let rt = runtime();
    serve(
        &rt,
        &env.socket(),
        frame(0, br#"[{"success":false,"error":"no"}]"#),
        false,
    );
    env.set("I3SOCK", &env.socket());
    assert!(rt.block_on(Wm::I3.focus("11")).is_err());
}

#[test]
fn should_reject_an_i3_address_when_it_is_not_a_number() {
    let env = Env::new();
    let rt = runtime();
    let seen = serve(
        &rt,
        &env.socket(),
        frame(0, br#"[{"success":true}]"#),
        false,
    );
    env.set("I3SOCK", &env.socket());
    for bad in [
        "",
        "0x1",
        "1; exit",
        "-1",
        "11 focus",
        "999999999999999999999",
    ] {
        assert!(rt.block_on(Wm::I3.focus(bad)).is_err(), "{bad}");
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn should_return_an_error_when_the_i3_reply_is_malformed() {
    let env = Env::new();
    let rt = runtime();
    for reply in [
        frame(4, b"not json"),
        frame(4, b""),
        b"nope nope nope nope nope".to_vec(),
        b"i3-ipc\xff\xff\xff\xff\x04\x00\x00\x00".to_vec(),
        frame(4, b"{}")[..16].to_vec(),
    ] {
        let path = env
            .dir
            .join(format!("m{}.sock", NEXT.fetch_add(1, Ordering::Relaxed)));
        serve(&rt, &path, reply.clone(), false);
        env.set("SWAYSOCK", &path);
        let windows = rt.block_on(Wm::I3.windows());
        if let Ok(windows) = windows {
            assert!(windows.is_empty());
        }
    }
}

#[test]
fn should_return_an_error_when_the_i3_server_does_not_answer() {
    let env = Env::new();
    let rt = runtime();
    serve(&rt, &env.socket(), Vec::new(), true);
    env.set("SWAYSOCK", &env.socket());
    let start = Instant::now();
    assert!(rt.block_on(Wm::I3.windows()).is_err());
    assert!(rt.block_on(Wm::I3.focus("1")).is_err());
    assert!(start.elapsed() < Duration::from_secs(4));
}
