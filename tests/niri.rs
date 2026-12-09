#![cfg(target_os = "linux")]
mod common;

use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use switchboard::{
    nav::focus::Confirm,
    wm::{NiriEvents, NiriUpdate, Wm, parse_niri_windows},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

// Every test here sets the IPC socket variables, so they run one at a time.
static LOCK: Mutex<()> = Mutex::new(());
static NEXT: AtomicU32 = AtomicU32::new(0);

const VARS: [&str; 9] = [
    "NIRI_SOCKET",
    "SWAYSOCK",
    "I3SOCK",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "XDG_RUNTIME_DIR",
    "PATH",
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
            "switchboard-niri-{}-{}",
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
            // An empty PATH keeps a session re-detect from reading the real systemd manager.
            std::env::set_var("PATH", &dir);
        }
        Env {
            dir,
            saved,
            _guard: guard,
        }
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("niri.sock")
    }

    fn set_socket(&self, path: &Path) {
        // Safe: LOCK is held for the life of Env.
        unsafe { std::env::set_var("NIRI_SOCKET", path) };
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

fn fixture_bytes(path: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/niri")
            .join(path),
    )
    .unwrap()
}

fn reply(path: &str, key: &str) -> Value {
    let reply: Value = serde_json::from_slice(&fixture_bytes(path)).unwrap();
    reply["Ok"][key].clone()
}

fn fixture_windows() -> Vec<switchboard::wm::Window> {
    parse_niri_windows(
        &reply("windows.json", "Windows"),
        &reply("workspaces.json", "Workspaces"),
    )
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

// Answers each request line from `replies`; an unknown request gets an error reply.
// A request with no reply hangs, so a client that waits for one times out.
fn serve(
    rt: &tokio::runtime::Runtime,
    path: &Path,
    replies: HashMap<&'static str, Vec<u8>>,
) -> Arc<Mutex<Vec<String>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(path).unwrap()
    };
    let log = seen.clone();
    let replies = Arc::new(replies);
    rt.spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let log = log.clone();
            let replies = replies.clone();
            tokio::spawn(async move {
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                if stream.read_line(&mut line).await.is_err() {
                    return;
                }
                let request = line.trim_end().to_string();
                log.lock().unwrap().push(request.clone());
                let answer = match replies.get(request.as_str()) {
                    Some(answer) if answer.is_empty() => {
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        return;
                    }
                    Some(answer) => answer.clone(),
                    None => b"{\"Err\":\"unknown request\"}\n".to_vec(),
                };
                let _ = stream.get_mut().write_all(&answer).await;
                // The event stream stays open, as niri keeps it.
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
        }
    });
    seen
}

fn updates(lines: &[u8]) -> Vec<NiriUpdate> {
    let mut events = NiriEvents::default();
    lines
        .split(|b| *b == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| events.read(line))
        .collect()
}

fn focus(id: Option<&str>) -> NiriUpdate {
    NiriUpdate {
        focus: Some(id.map(String::from)),
        layout: false,
    }
}

#[test]
fn should_parse_windows_when_given_a_niri_windows_reply() {
    let windows = fixture_windows();
    assert_eq!(windows.len(), 5);
    let by = |id: &str| windows.iter().find(|w| w.address == id).unwrap();
    let claude = by("12");
    assert_eq!(claude.pid, 2448536);
    assert_eq!(claude.class, "org.wezfurlong.wezterm");
    assert_eq!(claude.title, "claude");
    assert_eq!(claude.workspace, 3);
    assert_eq!(claude.at, (2, 1));
    assert!(claude.focused);
    assert_eq!(by("7").at, (1, 2));
    assert!(!by("7").focused);
    assert_eq!(windows.iter().filter(|w| w.focused).count(), 1);
}

#[test]
fn should_number_workspaces_by_output_then_index_when_the_window_names_a_workspace_id() {
    let windows = fixture_windows();
    let by = |id: &str| windows.iter().find(|w| w.address == id).unwrap();
    assert_eq!(by("19").workspace, 1);
    assert_eq!(by("21").workspace, 2);
    assert_eq!(by("12").workspace, 3);
    assert_eq!(by("23").workspace, 0);
    let unknown = parse_niri_windows(&reply("windows.json", "Windows"), &json!([]));
    assert!(unknown.iter().all(|w| w.workspace == 0));
}

#[test]
fn should_give_each_workspace_its_own_number_when_two_monitors_share_an_index() {
    let windows = fixture_windows();
    let by = |id: &str| windows.iter().find(|w| w.address == id).unwrap();
    assert_ne!(by("19").workspace, by("21").workspace);
    let numbers: std::collections::HashSet<i64> = windows
        .iter()
        .map(|w| w.workspace)
        .filter(|n| *n != 0)
        .collect();
    assert_eq!(numbers.len(), 3);
}

#[test]
fn should_keep_the_niri_index_when_there_is_one_monitor() {
    let windows = parse_niri_windows(
        &json!([
            {"id": 1, "workspace_id": 40},
            {"id": 2, "workspace_id": 9},
            {"id": 3, "workspace_id": 12}
        ]),
        &json!([
            {"id": 12, "idx": 3, "output": "eDP-1"},
            {"id": 40, "idx": 1, "output": "eDP-1"},
            {"id": 9, "idx": 2, "output": "eDP-1"}
        ]),
    );
    let numbers: Vec<i64> = windows.iter().map(|w| w.workspace).collect();
    assert_eq!(numbers, [1, 2, 3]);
}

#[test]
fn should_number_workspaces_without_an_output_last_when_niri_has_no_monitor_for_them() {
    let windows = parse_niri_windows(
        &json!([{"id": 1, "workspace_id": 7}, {"id": 2, "workspace_id": 8}]),
        &json!([
            {"id": 7, "idx": 1, "output": null},
            {"id": 8, "idx": 1, "output": "DP-2"}
        ]),
    );
    let numbers: Vec<i64> = windows.iter().map(|w| w.workspace).collect();
    assert_eq!(numbers, [2, 1]);
}

#[test]
fn should_fill_defaults_when_a_window_lacks_a_position_pid_or_app_id() {
    let windows = fixture_windows();
    let by = |id: &str| windows.iter().find(|w| w.address == id).unwrap();
    assert_eq!(by("19").at, (0, 0));
    let xwayland = by("21");
    assert_eq!((xwayland.pid, xwayland.class.as_str()), (0, ""));
    assert_eq!(xwayland.at, (1, 1));
    assert_eq!(xwayland.tag, None);
    let bare = parse_niri_windows(&json!([{"id": 4, "workspace_id": 1}]), &json!([]));
    assert_eq!(bare[0].at, (0, 0));
}

#[test]
fn should_skip_entries_when_the_niri_reply_is_malformed() {
    for bad in [
        json!(null),
        json!({}),
        json!("Windows"),
        json!([null, 5, "x", {"title": "no id"}, {"id": -1}, {"id": "12"}]),
    ] {
        assert!(parse_niri_windows(&bad, &json!(null)).is_empty(), "{bad}");
    }
    let windows = parse_niri_windows(
        &json!([{"id": 4, "pid": 99999999999i64, "workspace_id": "3"}]),
        &json!([{"id": 3, "idx": 2}]),
    );
    assert_eq!((windows[0].pid, windows[0].workspace), (0, 0));
}

#[test]
fn should_confirm_focus_when_reading_a_niri_event_stream() {
    let updates = updates(&fixture_bytes("events.jsonl"));
    let focus_events: Vec<Option<String>> =
        updates.iter().filter_map(|u| u.focus.clone()).collect();
    let ids = |ids: &[Option<&str>]| -> Vec<Option<String>> {
        ids.iter().map(|id| id.map(String::from)).collect()
    };
    assert_eq!(
        focus_events,
        ids(&[
            Some("12"),
            Some("7"),
            Some("7"),
            Some("30"),
            Some("30"),
            None,
            Some("12"),
        ])
    );
    assert_eq!(updates.last().unwrap(), &focus(Some("12")));
}

#[test]
fn should_report_a_layout_change_when_windows_open_close_or_move() {
    let layout: Vec<bool> = updates(&fixture_bytes("events.jsonl"))
        .iter()
        .map(|u| u.layout)
        .collect();
    assert_eq!(
        layout,
        [
            false, // the EventStream reply
            true,  // WorkspacesChanged
            true,  // WindowsChanged
            false, false, false, false, false, false, false, // title change on a known window
            true,  // a new window
            false, true, // WindowLayoutsChanged
            true, // WindowClosed
            false, false,
        ]
    );
}

#[test]
fn should_not_report_a_layout_change_when_only_a_title_changes() {
    let mut events = NiriEvents::default();
    let window = |title: &str, workspace: u64, floating: bool| {
        let event = json!({"WindowOpenedOrChanged": {"window": {
            "id": 5, "title": title, "workspace_id": workspace,
            "is_floating": floating, "is_focused": false
        }}});
        serde_json::to_vec(&event).unwrap()
    };
    assert!(events.read(&window("a", 1, false)).layout);
    assert!(!events.read(&window("b", 1, false)).layout);
    assert!(events.read(&window("b", 2, false)).layout);
    assert!(events.read(&window("b", 2, true)).layout);
    assert!(!events.read(&window("c", 2, true)).layout);
    events.read(br#"{"WindowClosed":{"id":5}}"#);
    assert!(events.read(&window("c", 2, true)).layout);
}

#[test]
fn should_ignore_lines_when_the_event_is_unknown_or_malformed() {
    let mut events = NiriEvents::default();
    for line in [
        &b""[..],
        b"not json",
        b"[]",
        b"{}",
        b"null",
        b"{\"SomeFutureEvent\":{\"id\":3}}",
        b"{\"WindowFocusChanged\"",
    ] {
        assert_eq!(events.read(line), NiriUpdate::default());
    }
    assert_eq!(
        events.read(br#"{"WindowFocusChanged":{"id":"3"}}"#),
        focus(None)
    );
    assert_eq!(events.read(br#"{"WindowFocusChanged":{}}"#), focus(None));
}

#[test]
fn should_confirm_focus_from_the_event_socket_when_niri_reports_the_focused_window() {
    let env = Env::new();
    let rt = runtime();
    let stream = fixture_bytes("events.jsonl");
    let lines: Vec<Vec<u8>> = stream
        .split_inclusive(|b| *b == b'\n')
        .map(<[u8]>::to_vec)
        .collect();
    assert_eq!(lines.len(), 16);
    let (feed, mut fed) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
    let listener = {
        let _enter = rt.enter();
        UnixListener::bind(env.socket()).unwrap()
    };
    let (request_tx, request) = tokio::sync::oneshot::channel();
    rt.spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        let _ = request_tx.send(line);
        while let Some(bytes) = fed.recv().await {
            stream.get_mut().write_all(&bytes).await.unwrap();
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    env.set_socket(&env.socket());
    let (desktop, request) = rt.block_on(async {
        let changed = Arc::new(tokio::sync::Notify::new());
        let (active_tx, mut active) = tokio::sync::watch::channel(None);
        let (desktop_tx, desktop) = tokio::sync::watch::channel(None);
        let task = tokio::spawn(switchboard::wm::watch_layout(
            changed.clone(),
            active_tx,
            desktop_tx,
        ));
        let wait = Duration::from_secs(3);
        // Each step feeds the stream up to a focus event and waits for the watcher to publish it.
        let mut sent = 0;
        for (end, wanted) in [
            (3, Some("12")),
            (8, Some("7")),
            (15, None),
            (16, Some("12")),
        ] {
            for line in &lines[sent..end] {
                feed.send(line.clone()).unwrap();
            }
            sent = end;
            let wanted = wanted.map(String::from);
            let found = tokio::time::timeout(wait, active.wait_for(|a| *a == wanted)).await;
            assert!(found.is_ok(), "{wanted:?}");
        }
        assert!(tokio::time::timeout(wait, changed.notified()).await.is_ok());
        task.abort();
        (*desktop.borrow(), request.await.unwrap())
    });
    assert_eq!(desktop, Some(Wm::Niri));
    assert_eq!(request, "\"EventStream\"\n");
}

#[test]
fn should_confirm_on_the_active_window_event_when_the_desktop_is_niri() {
    assert_eq!(
        Wm::Niri.focus_strategy().confirm(),
        Confirm::ActiveWindowEvent
    );
    assert_eq!(Wm::Niri.name(), "niri");
}

#[test]
fn should_detect_niri_when_only_the_niri_socket_is_set() {
    let env = Env::new();
    assert_ne!(Wm::detect(), Some(Wm::Niri));
    std::fs::write(env.socket(), b"").unwrap();
    env.set_socket(&env.socket());
    assert_eq!(Wm::detect(), Some(Wm::Niri));
}

#[test]
fn should_not_detect_niri_when_the_niri_socket_file_is_gone() {
    let env = Env::new();
    env.set_socket(&env.socket());
    assert_ne!(Wm::detect(), Some(Wm::Niri));
}

#[test]
fn should_report_unavailable_when_the_niri_socket_is_missing() {
    let env = Env::new();
    assert!(!Wm::Niri.available());
    env.set_socket(&env.socket());
    assert!(!Wm::Niri.available());
    let rt = runtime();
    assert!(rt.block_on(Wm::Niri.windows()).is_err());
    assert!(rt.block_on(Wm::Niri.active_address()).is_err());
}

#[test]
fn should_read_windows_and_active_address_when_niri_answers() {
    let env = Env::new();
    let rt = runtime();
    let focused = json!({"Ok": {"FocusedWindow": reply("windows.json", "Windows")[0]}});
    let mut focused = serde_json::to_vec(&focused).unwrap();
    focused.push(b'\n');
    let seen = serve(
        &rt,
        &env.socket(),
        HashMap::from([
            ("\"Windows\"", fixture_bytes("windows.json")),
            ("\"Workspaces\"", fixture_bytes("workspaces.json")),
            ("\"FocusedWindow\"", focused),
        ]),
    );
    env.set_socket(&env.socket());
    assert!(Wm::Niri.available());
    assert_eq!(rt.block_on(Wm::Niri.windows()).unwrap(), fixture_windows());
    assert_eq!(
        rt.block_on(Wm::Niri.active_address()).unwrap().as_deref(),
        Some("12")
    );
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        ["\"Windows\"", "\"Workspaces\"", "\"FocusedWindow\""]
    );
}

#[test]
fn should_report_no_active_window_when_niri_has_none_focused() {
    let env = Env::new();
    let rt = runtime();
    serve(
        &rt,
        &env.socket(),
        HashMap::from([(
            "\"FocusedWindow\"",
            b"{\"Ok\":{\"FocusedWindow\":null}}\n".to_vec(),
        )]),
    );
    env.set_socket(&env.socket());
    assert_eq!(rt.block_on(Wm::Niri.active_address()).unwrap(), None);
}

#[test]
fn should_send_a_focus_window_action_when_focusing_a_niri_window() {
    let env = Env::new();
    let rt = runtime();
    let seen = serve(
        &rt,
        &env.socket(),
        HashMap::from([(
            r#"{"Action":{"FocusWindow":{"id":12}}}"#,
            b"{\"Ok\":\"Handled\"}\n".to_vec(),
        )]),
    );
    env.set_socket(&env.socket());
    rt.block_on(Wm::Niri.focus("12")).unwrap();
    assert!(rt.block_on(Wm::Niri.focus("13")).is_err());
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [
            r#"{"Action":{"FocusWindow":{"id":12}}}"#,
            r#"{"Action":{"FocusWindow":{"id":13}}}"#
        ]
    );
}

#[test]
fn should_reject_a_niri_address_when_it_is_not_a_window_id() {
    let env = Env::new();
    let rt = runtime();
    let seen = serve(&rt, &env.socket(), HashMap::new());
    env.set_socket(&env.socket());
    for bad in [
        "",
        "0x1",
        "+1",
        "-1",
        "1; exit",
        "12 ",
        "99999999999999999999999",
    ] {
        assert!(rt.block_on(Wm::Niri.focus(bad)).is_err(), "{bad}");
    }
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn should_return_an_error_when_the_niri_reply_is_malformed() {
    let env = Env::new();
    let rt = runtime();
    for answer in [
        &b"not json\n"[..],
        b"{\"Ok\":{\"Windows\":[]}",
        b"{\"Ok\":{\"Workspaces\":[]}}\n",
        b"{\"Err\":\"nope\"}\n",
        b"{}\n",
        b"\"Handled\"\n",
    ] {
        let path = env
            .dir
            .join(format!("m{}.sock", NEXT.fetch_add(1, Ordering::Relaxed)));
        serve(
            &rt,
            &path,
            HashMap::from([
                ("\"Windows\"", answer.to_vec()),
                ("\"FocusedWindow\"", answer.to_vec()),
            ]),
        );
        env.set_socket(&path);
        let shown = String::from_utf8_lossy(answer);
        assert!(rt.block_on(Wm::Niri.windows()).is_err(), "{shown}");
        assert!(rt.block_on(Wm::Niri.active_address()).is_err(), "{shown}");
    }
}

#[test]
fn should_return_an_error_when_the_niri_server_does_not_answer() {
    let env = Env::new();
    let rt = runtime();
    serve(
        &rt,
        &env.socket(),
        HashMap::from([
            ("\"Windows\"", Vec::new()),
            ("{\"Action\":{\"FocusWindow\":{\"id\":1}}}", Vec::new()),
        ]),
    );
    env.set_socket(&env.socket());
    let start = Instant::now();
    assert!(rt.block_on(Wm::Niri.windows()).is_err());
    assert!(rt.block_on(Wm::Niri.focus("1")).is_err());
    assert!(start.elapsed() < Duration::from_secs(4));
}
