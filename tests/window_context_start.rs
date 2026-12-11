#![cfg(all(feature = "attention", target_os = "linux"))]
mod common;

use std::{
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard::{
    model::{
        events::{Event, EventKind, WindowContext},
        live::LiveView,
    },
    wm::Wm,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
    sync::{mpsc, watch},
};

// Every test here sets the runtime directory variables, so they run one at a time.
static LOCK: Mutex<()> = Mutex::new(());
static NEXT: AtomicU32 = AtomicU32::new(0);

const VARS: [&str; 7] = [
    "XDG_RUNTIME_DIR",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
    "SWITCHBOARD_TERMINAL_CLASSES",
    "SWITCHBOARD_PROJECTS",
];

struct Env {
    root: PathBuf,
    proc: PathBuf,
    hypr: PathBuf,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl Env {
    fn new() -> Env {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root = common::scratch(format!(
            "switchboard-ctxstart-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let proc = root.join("proc");
        let hypr = root.join("hypr").join("sig");
        std::fs::create_dir_all(&proc).unwrap();
        std::fs::create_dir_all(&hypr).unwrap();
        let saved = VARS.iter().map(|v| (*v, std::env::var_os(v))).collect();
        // Safe: LOCK serializes every test in this binary.
        unsafe {
            std::env::set_var("XDG_RUNTIME_DIR", &root);
            std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", "sig");
            std::env::remove_var("SWAYSOCK");
            std::env::set_var("I3SOCK", root.join("i3.sock"));
            std::env::set_var("SWITCHBOARD_TERMINAL_CLASSES", "foot");
            std::env::set_var("SWITCHBOARD_PROJECTS", root.join("projects.json"));
        }
        Env {
            root,
            proc,
            hypr,
            saved,
            _guard: guard,
        }
    }

    fn repo(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        dir.canonicalize().unwrap()
    }

    fn process(
        &self,
        pid: i32,
        pgrp: i32,
        (tty, tpgid): (i32, i32),
        cwd: Option<&Path>,
        children: &[i32],
    ) {
        let base = self.proc.join(pid.to_string());
        std::fs::create_dir_all(base.join("task").join(pid.to_string())).unwrap();
        std::fs::write(
            base.join("stat"),
            format!("{pid} (x) S 1 {pgrp} {pgrp} {tty} {tpgid} 4194304 100 0 0 0\n"),
        )
        .unwrap();
        let list: Vec<String> = children.iter().map(i32::to_string).collect();
        std::fs::write(
            base.join("task").join(pid.to_string()).join("children"),
            list.join(" "),
        )
        .unwrap();
        if let Some(cwd) = cwd {
            symlink(cwd, base.join("cwd")).unwrap();
        }
    }

    fn foot(&self, pid: i32, shell: i32, tty: i32, cwd: &Path) {
        self.process(pid, pid, (0, 0), None, &[shell]);
        self.process(shell, shell, (tty, shell), Some(cwd), &[]);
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
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

// Answers the client list and the active window from the next window; the last one repeats.
fn serve_requests(
    rt: &tokio::runtime::Runtime,
    path: &Path,
    windows: Vec<&'static str>,
) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(path).unwrap()
    };
    let log = seen.clone();
    rt.spawn(async move {
        let mut served = 0;
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 4096];
            let Ok(n) = stream.read(&mut buf).await else {
                continue;
            };
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            let window = windows[served.min(windows.len() - 1)];
            let reply = match request.as_str() {
                "j/clients" => format!("[{window}]"),
                _ => {
                    served += 1;
                    window.to_string()
                }
            };
            log.lock().unwrap().push(request);
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    seen
}

fn serve_events(rt: &tokio::runtime::Runtime, path: &Path) -> Arc<AtomicUsize> {
    let connections = Arc::new(AtomicUsize::new(0));
    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(path).unwrap()
    };
    let count = connections.clone();
    rt.spawn(async move {
        let mut held = Vec::new();
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            count.fetch_add(1, Ordering::SeqCst);
            held.push(stream);
        }
    });
    connections
}

// Answers each tree request with the next focused window; the last one repeats.
fn serve_i3(rt: &tokio::runtime::Runtime, path: &Path, focused: Vec<(i64, &'static str, i32)>) {
    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(path).unwrap()
    };
    rt.spawn(async move {
        let mut served = 0;
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut header = [0u8; 14];
            if stream.read_exact(&mut header).await.is_err() {
                continue;
            }
            let (id, app, pid) = focused[served.min(focused.len() - 1)];
            served += 1;
            let tree = serde_json::json!({"type": "root", "nodes": [{"type": "workspace", "num": 1, "nodes": [
                {"type": "con", "id": id, "pid": pid, "app_id": app, "focused": true},
                {"type": "con", "id": 99, "pid": 1, "app_id": "idle", "focused": false},
            ]}]})
            .to_string();
            let mut reply = b"i3-ipc".to_vec();
            reply.extend_from_slice(&(tree.len() as u32).to_ne_bytes());
            reply.extend_from_slice(&4u32.to_ne_bytes());
            reply.extend_from_slice(tree.as_bytes());
            let _ = stream.write_all(&reply).await;
        }
    });
}

fn active(address: &str, class: &str, pid: i32) -> &'static str {
    format!(r#"{{"address":"{address}","class":"{class}","pid":{pid},"mapped":true}}"#).leak()
}

fn windows(events: &mut mpsc::Receiver<Event>) -> Vec<WindowContext> {
    let mut out = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let EventKind::Window(window) = event.kind {
            out.push(window);
        }
    }
    out
}

fn wait(rt: &tokio::runtime::Runtime, ms: u64) {
    rt.block_on(async { tokio::time::sleep(Duration::from_millis(ms)).await });
}

struct Started {
    _tx: mpsc::Sender<Event>,
    rx: mpsc::Receiver<Event>,
    active: watch::Sender<Option<String>>,
    desktop: watch::Sender<Option<Wm>>,
}

fn start(rt: &tokio::runtime::Runtime, env: &Env, wm: Option<Wm>) -> Started {
    let (tx, rx) = mpsc::channel(16);
    let (_live_tx, live) = watch::channel(Arc::new(LiveView::default()));
    let (active, active_rx) = watch::channel(None);
    let (desktop, desktop_rx) = watch::channel(wm);
    rt.spawn(switchboard::window_context::run_with(
        env.proc.clone(),
        live,
        tx.downgrade(),
        active_rx,
        desktop_rx,
    ));
    Started {
        _tx: tx,
        rx,
        active,
        desktop,
    }
}

#[test]
fn should_emit_the_current_context_once_at_start_when_a_window_is_already_focused() {
    let env = Env::new();
    let repo = env.repo("alpha");
    env.foot(100, 101, 34816, &repo);
    let rt = runtime();
    let seen = serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xa", "foot", 100)],
    );
    let mut started = start(&rt, &env, Some(Wm::Hyprland));
    wait(&rt, 500);
    assert_eq!(
        windows(&mut started.rx),
        vec![WindowContext {
            app: "foot".into(),
            pid: 100,
            project: Some(repo),
        }]
    );
    assert_eq!(*seen.lock().unwrap(), vec!["j/clients", "j/activewindow"]);
}

#[test]
fn should_emit_a_non_terminal_app_at_start_when_it_is_already_focused() {
    let env = Env::new();
    let rt = runtime();
    serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xr", "limpid", 4242)],
    );
    let mut started = start(&rt, &env, Some(Wm::Hyprland));
    wait(&rt, 500);
    assert_eq!(
        windows(&mut started.rx),
        vec![WindowContext {
            app: "limpid".into(),
            pid: 4242,
            project: None,
        }]
    );
}

#[test]
fn should_emit_nothing_at_start_when_no_window_is_focused() {
    let env = Env::new();
    let rt = runtime();
    let seen = serve_requests(&rt, &env.hypr.join(".socket.sock"), vec!["{}"]);
    let mut started = start(&rt, &env, Some(Wm::Hyprland));
    wait(&rt, 500);
    assert!(windows(&mut started.rx).is_empty());
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn should_open_no_event_socket_when_the_desktop_is_hyprland() {
    let env = Env::new();
    let rt = runtime();
    serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xa", "firefox", 900), active("0xb", "limpid", 4242)],
    );
    let connections = serve_events(&rt, &env.hypr.join(".socket2.sock"));
    let mut started = start(&rt, &env, Some(Wm::Hyprland));
    wait(&rt, 300);
    started.active.send_replace(Some("0xb".into()));
    wait(&rt, 300);
    assert_eq!(windows(&mut started.rx).len(), 2);
    assert_eq!(connections.load(Ordering::SeqCst), 0);
}

#[test]
fn should_emit_the_new_context_when_the_watch_reports_another_window() {
    let env = Env::new();
    let repo = env.repo("alpha");
    env.foot(100, 101, 34816, &repo);
    let rt = runtime();
    serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xa", "foot", 100), active("0xb", "firefox", 900)],
    );
    let mut started = start(&rt, &env, Some(Wm::Hyprland));
    wait(&rt, 300);
    started.active.send_replace(Some("0xb".into()));
    wait(&rt, 300);
    assert_eq!(
        windows(&mut started.rx),
        vec![
            WindowContext {
                app: "foot".into(),
                pid: 100,
                project: Some(repo),
            },
            WindowContext {
                app: "firefox".into(),
                pid: 900,
                project: None,
            },
        ]
    );
}

#[test]
fn should_ask_nothing_when_the_watch_reports_the_resolved_window_or_none() {
    let env = Env::new();
    let rt = runtime();
    let seen = serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xa", "firefox", 900)],
    );
    let mut started = start(&rt, &env, Some(Wm::Hyprland));
    wait(&rt, 300);
    started.active.send_replace(None);
    wait(&rt, 100);
    started.active.send_replace(Some("0xa".into()));
    wait(&rt, 300);
    assert_eq!(windows(&mut started.rx).len(), 1);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn should_keep_watching_when_the_start_query_fails() {
    let env = Env::new();
    let rt = runtime();
    let socket = env.hypr.join(".socket.sock");
    std::fs::write(&socket, b"").unwrap();
    let mut started = start(&rt, &env, Some(Wm::Hyprland));
    wait(&rt, 300);
    assert!(windows(&mut started.rx).is_empty());
    std::fs::remove_file(&socket).unwrap();
    serve_requests(&rt, &socket, vec![active("0xa", "firefox", 900)]);
    started.active.send_replace(Some("0xa".into()));
    wait(&rt, 300);
    assert_eq!(windows(&mut started.rx).len(), 1);
}

#[test]
fn should_wait_for_the_desktop_when_none_is_detected_yet() {
    let env = Env::new();
    let rt = runtime();
    let seen = serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xa", "firefox", 900)],
    );
    let mut started = start(&rt, &env, None);
    wait(&rt, 300);
    assert!(seen.lock().unwrap().is_empty());
    started.desktop.send_replace(Some(Wm::Hyprland));
    wait(&rt, 300);
    assert_eq!(windows(&mut started.rx).len(), 1);
}

#[test]
fn should_resolve_the_front_project_when_the_desktop_is_i3() {
    let env = Env::new();
    let repo = env.repo("alpha");
    env.foot(100, 101, 34816, &repo);
    let rt = runtime();
    serve_i3(
        &rt,
        &env.root.join("i3.sock"),
        vec![(5, "firefox", 900), (7, "foot", 100)],
    );
    let mut started = start(&rt, &env, Some(Wm::I3));
    wait(&rt, 300);
    started.active.send_replace(Some("7".into()));
    wait(&rt, 300);
    assert_eq!(
        windows(&mut started.rx),
        vec![
            WindowContext {
                app: "firefox".into(),
                pid: 900,
                project: None,
            },
            WindowContext {
                app: "foot".into(),
                pid: 100,
                project: Some(repo),
            },
        ]
    );
}
