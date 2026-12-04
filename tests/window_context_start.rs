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
use switchboard::model::{
    events::{Event, EventKind, WindowContext},
    live::LiveView,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
    sync::{mpsc, watch},
};

// Every test here sets the runtime directory variables, so they run one at a time.
static LOCK: Mutex<()> = Mutex::new(());
static NEXT: AtomicU32 = AtomicU32::new(0);

const VARS: [&str; 4] = [
    "XDG_RUNTIME_DIR",
    "HYPRLAND_INSTANCE_SIGNATURE",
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

// Answers each request with the next reply; the last one repeats.
fn serve_requests(
    rt: &tokio::runtime::Runtime,
    path: &Path,
    replies: Vec<&'static str>,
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
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..n]).into());
            let reply = replies[served.min(replies.len() - 1)];
            served += 1;
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    seen
}

// Closes the first `drops` connections at once and holds every later one open.
fn serve_events(rt: &tokio::runtime::Runtime, path: &Path, drops: usize) -> Arc<AtomicUsize> {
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
            if count.fetch_add(1, Ordering::SeqCst) >= drops {
                held.push(stream);
            }
        }
    });
    connections
}

fn active(address: &str, class: &str, pid: i32) -> &'static str {
    format!(r#"{{"address":"{address}","class":"{class}","pid":{pid}}}"#).leak()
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

fn start(rt: &tokio::runtime::Runtime, env: &Env) -> (mpsc::Sender<Event>, mpsc::Receiver<Event>) {
    let (tx, rx) = mpsc::channel(16);
    let (_live_tx, live) = watch::channel(Arc::new(LiveView::default()));
    rt.spawn(switchboard::window_context::run_with(
        env.proc.clone(),
        live,
        tx.downgrade(),
    ));
    (tx, rx)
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
    serve_events(&rt, &env.hypr.join(".socket2.sock"), 0);
    let (_tx, mut rx) = start(&rt, &env);
    wait(&rt, 500);
    assert_eq!(
        windows(&mut rx),
        vec![WindowContext {
            app: "foot".into(),
            pid: 100,
            project: Some(repo),
        }]
    );
    assert_eq!(*seen.lock().unwrap(), vec!["j/activewindow".to_string()]);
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
    serve_events(&rt, &env.hypr.join(".socket2.sock"), 0);
    let (_tx, mut rx) = start(&rt, &env);
    wait(&rt, 500);
    assert_eq!(
        windows(&mut rx),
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
    serve_events(&rt, &env.hypr.join(".socket2.sock"), 0);
    let (_tx, mut rx) = start(&rt, &env);
    wait(&rt, 500);
    assert!(windows(&mut rx).is_empty());
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[test]
fn should_emit_nothing_extra_when_the_context_is_unchanged_after_reconnect() {
    let env = Env::new();
    let repo = env.repo("alpha");
    env.foot(100, 101, 34816, &repo);
    let rt = runtime();
    let seen = serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xa", "foot", 100)],
    );
    let connections = serve_events(&rt, &env.hypr.join(".socket2.sock"), 1);
    let (_tx, mut rx) = start(&rt, &env);
    wait(&rt, 3_000);
    assert_eq!(connections.load(Ordering::SeqCst), 2);
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert_eq!(windows(&mut rx).len(), 1);
}

#[test]
fn should_emit_the_new_context_after_reconnect_when_focus_moved_while_disconnected() {
    let env = Env::new();
    let repo = env.repo("alpha");
    env.foot(100, 101, 34816, &repo);
    let rt = runtime();
    serve_requests(
        &rt,
        &env.hypr.join(".socket.sock"),
        vec![active("0xa", "foot", 100), active("0xb", "firefox", 900)],
    );
    let connections = serve_events(&rt, &env.hypr.join(".socket2.sock"), 1);
    let (_tx, mut rx) = start(&rt, &env);
    wait(&rt, 3_000);
    assert_eq!(connections.load(Ordering::SeqCst), 2);
    assert_eq!(
        windows(&mut rx),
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
fn should_keep_watching_when_the_start_query_fails() {
    let env = Env::new();
    let rt = runtime();
    let connections = serve_events(&rt, &env.hypr.join(".socket2.sock"), 0);
    std::fs::write(env.hypr.join(".socket.sock"), b"").unwrap();
    let (_tx, mut rx) = start(&rt, &env);
    wait(&rt, 300);
    assert!(windows(&mut rx).is_empty());
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}
