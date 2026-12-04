#![cfg(feature = "attention")]
// The daemon tests need Linux-only helpers.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
mod common;

use serde_json::{Value, json};
use std::{
    collections::HashSet,
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use switchboard::{
    Event,
    config::Reader,
    reader_wire::{self, Kind, Page},
    model::events::EventKind,
    provider::{self, Datagram},
    readers::{self, Change, Found, Readers, Report, Row, Session, Snapshot},
    sys::{ProcState, Stat},
};
use tokio::sync::{mpsc, watch};

const NOW: i64 = 1_800_000_000_000;
const BEAT: i64 = readers::HEARTBEAT_MS;

fn show(page: &str, agent: &str, session: &str) -> Kind {
    Kind::Show(Page {
        page: page.into(),
        title: format!("title of {page}"),
        agent: agent.into(),
        session: session.into(),
    })
}

fn attach(pid: i32, window: u32, page: &str, agent: &str, session: &str) -> Change {
    Change::Attach {
        pid,
        starttime: 7,
        window,
        resource: page.into(),
        title: format!("title of {page}"),
        agent: Some(agent.into()),
        session: Some(session.into()),
    }
}

// Pid 10 has window 1 on session "abc" and window 2 on session "def"; neither is focused.
fn two_windows() -> Readers {
    let mut readers = Readers::default();
    assert!(
        readers
            .apply(10, 7, NOW, 1, show("/a.md", "claude", "abc"))
            .is_empty()
    );
    assert!(
        readers
            .apply(10, 7, NOW, 2, show("/d.md", "codex", "def"))
            .is_empty()
    );
    readers
}

fn focused_on_abc() -> Readers {
    let mut readers = two_windows();
    assert_eq!(
        readers.apply(10, 7, NOW + 1, 1, Kind::Focus),
        [attach(10, 1, "/a.md", "claude", "abc")]
    );
    readers
}

#[test]
fn should_not_attach_when_a_window_shows_a_session_but_has_no_focus() {
    let mut readers = Readers::default();
    assert!(readers.apply(10, 7, NOW, 1, Kind::Open).is_empty());
    assert!(
        readers
            .apply(10, 7, NOW, 1, show("/a.md", "claude", "abc"))
            .is_empty()
    );
}

#[test]
fn should_attach_to_the_focused_window_when_one_pid_has_two_windows_on_different_sessions() {
    let mut readers = focused_on_abc();
    assert_eq!(
        readers.apply(10, 7, NOW + 2, 2, Kind::Focus),
        [attach(10, 2, "/d.md", "codex", "def")]
    );
    assert_eq!(
        readers.apply(10, 7, NOW + 3, 1, Kind::Focus),
        [attach(10, 1, "/a.md", "claude", "abc")]
    );
}

#[test]
fn should_keep_each_window_with_its_own_session_when_one_pid_has_two_windows() {
    let readers = focused_on_abc();
    let snapshot = Snapshot::build(&readers, &[], None);
    let rows: Vec<_> = snapshot
        .rows
        .iter()
        .map(|r| (r.window, r.session.clone(), r.resource.clone(), r.focused))
        .collect();
    assert_eq!(
        rows,
        [
            (1, Some("abc".into()), "/a.md".into(), true),
            (2, Some("def".into()), "/d.md".into(), false),
        ]
    );
}

#[test]
fn should_not_attach_when_an_unfocused_window_changes_buffer() {
    let mut readers = focused_on_abc();
    assert!(
        readers
            .apply(10, 7, NOW + 2, 2, show("/e.md", "claude", "xyz"))
            .is_empty()
    );
}

#[test]
fn should_move_attention_when_the_focused_window_switches_buffer() {
    let mut readers = focused_on_abc();
    assert_eq!(
        readers.apply(10, 7, NOW + 2, 1, show("/b.md", "claude", "abc")),
        [attach(10, 1, "/b.md", "claude", "abc")]
    );
    assert_eq!(
        readers.apply(10, 7, NOW + 3, 1, show("/x.md", "claude", "xyz")),
        [attach(10, 1, "/x.md", "claude", "xyz")]
    );
}

#[test]
fn should_detach_when_the_focused_window_moves_to_a_page_with_no_session() {
    let mut readers = focused_on_abc();
    assert_eq!(
        readers.apply(10, 7, NOW + 2, 1, show("/notes.md", "", "")),
        [Change::Detach { pid: 10 }]
    );
    assert!(
        readers
            .apply(10, 7, NOW + 3, 1, show("/other.md", "", ""))
            .is_empty()
    );
}

#[test]
fn should_give_no_attachment_when_a_focused_page_names_no_session() {
    let mut readers = Readers::default();
    readers.apply(10, 7, NOW, 1, show("/notes.md", "claude", ""));
    assert!(readers.apply(10, 7, NOW, 1, Kind::Focus).is_empty());
    assert!(
        readers
            .apply(10, 7, NOW, 1, show("/bad.md", "claude", "a\nb"))
            .is_empty()
    );
}

#[test]
fn should_not_repeat_the_attach_when_a_heartbeat_resends_show_and_focus() {
    let mut readers = focused_on_abc();
    for beat in 1..4 {
        let at = NOW + beat * BEAT;
        assert!(
            readers
                .apply(10, 7, at, 1, show("/a.md", "claude", "abc"))
                .is_empty()
        );
        assert!(
            readers
                .apply(10, 7, at, 2, show("/d.md", "codex", "def"))
                .is_empty()
        );
        assert!(readers.apply(10, 7, at, 1, Kind::Focus).is_empty());
    }
}

#[test]
fn should_not_attach_again_when_only_the_title_changes() {
    let mut readers = focused_on_abc();
    let retitled = Kind::Show(Page {
        page: "/a.md".into(),
        title: "New title".into(),
        agent: "claude".into(),
        session: "abc".into(),
    });
    assert!(readers.apply(10, 7, NOW + 2, 1, retitled).is_empty());
}

#[test]
fn should_detach_when_every_window_is_blurred() {
    let mut readers = focused_on_abc();
    assert!(readers.apply(10, 7, NOW + 2, 2, Kind::Blur).is_empty());
    assert_eq!(
        readers.apply(10, 7, NOW + 3, 1, Kind::Blur),
        [Change::Detach { pid: 10 }]
    );
    assert_eq!(
        readers.apply(10, 7, NOW + 4, 1, Kind::Focus),
        [attach(10, 1, "/a.md", "claude", "abc")]
    );
}

#[test]
fn should_detach_when_the_focused_window_closes() {
    let mut readers = focused_on_abc();
    assert!(readers.apply(10, 7, NOW + 2, 2, Kind::Close).is_empty());
    assert_eq!(
        readers.apply(10, 7, NOW + 3, 1, Kind::Close),
        [Change::Detach { pid: 10 }]
    );
    assert!(Snapshot::build(&readers, &[], None).rows.is_empty());
}

#[test]
fn should_detach_when_the_reader_exits() {
    let mut readers = focused_on_abc();
    assert_eq!(
        readers.apply(10, 7, NOW + 2, 0, Kind::Exit),
        [Change::Detach { pid: 10 }]
    );
    assert!(readers.is_empty());
    assert!(readers.apply(10, 7, NOW + 3, 0, Kind::Exit).is_empty());
}

#[test]
fn should_detach_after_three_missed_heartbeats_when_the_reader_goes_silent() {
    let mut readers = focused_on_abc();
    assert!(readers.expire(NOW + 1 + 3 * BEAT).is_empty());
    assert_eq!(
        readers.expire(NOW + 2 + 3 * BEAT),
        [Change::Detach { pid: 10 }]
    );
    assert!(readers.expire(NOW + 10 * BEAT).is_empty());
}

#[test]
fn should_keep_a_reader_when_heartbeats_keep_arriving() {
    let mut readers = focused_on_abc();
    readers.apply(10, 7, NOW + 2 * BEAT, 1, show("/a.md", "claude", "abc"));
    assert!(readers.expire(NOW + 4 * BEAT).is_empty());
}

#[test]
fn should_detach_when_the_pid_dies_and_ignore_a_death_of_another_process() {
    let mut readers = focused_on_abc();
    assert!(readers.died(10, 99).is_empty());
    assert_eq!(readers.died(10, 7), [Change::Detach { pid: 10 }]);
}

#[test]
fn should_detach_then_attach_when_a_pid_is_reused_by_a_new_process() {
    let mut readers = focused_on_abc();
    readers.apply(10, 8, NOW + 5, 1, show("/a.md", "claude", "abc"));
    let out = readers.apply(10, 8, NOW + 5, 1, Kind::Focus);
    assert!(
        matches!(out[..], [Change::Attach { starttime: 8, .. }]),
        "{out:?}"
    );
    let mut readers = focused_on_abc();
    let out = readers.apply(10, 8, NOW + 5, 1, Kind::Focus);
    assert_eq!(out.first(), Some(&Change::Detach { pid: 10 }));
}

#[test]
fn should_prefix_the_session_with_the_source_when_the_agent_is_a_provider() {
    assert_eq!(
        readers::session_for("aider", "one"),
        Some(Session {
            agent: "aider".into(),
            id: "aider:one".into()
        })
    );
    assert_eq!(readers::session_for("claude", "abc").unwrap().id, "abc");
    assert_eq!(readers::session_for("", "abc").unwrap().id, "abc");
    assert_eq!(readers::session_for("claude", ""), None);
}

#[test]
fn should_send_limpid_datagrams_to_the_reader_path_and_json_to_the_provider_path() {
    let message = reader_wire::Message {
        pid: 42,
        window: 1,
        at: NOW,
        kind: Kind::Focus,
    };
    let bytes = reader_wire::encode(&message);
    assert!(matches!(provider::dispatch(&bytes, NOW), Ok(Datagram::Reader(m)) if m == message));
    let plain = json!({"v": 1, "source": "aider", "session_id": "one", "event": "RunStart"});
    assert!(matches!(
        provider::dispatch(plain.to_string().as_bytes(), NOW),
        Ok(Datagram::Provider(_))
    ));
    let mut tagged = plain;
    tagged["kind"] = json!("provider");
    assert!(matches!(
        provider::dispatch(tagged.to_string().as_bytes(), NOW),
        Ok(Datagram::Provider(_))
    ));
}

#[test]
fn should_reject_a_json_reader_message_when_it_uses_the_old_format() {
    let old = json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "close"});
    assert!(provider::dispatch(old.to_string().as_bytes(), NOW).is_err());
}

#[test]
fn should_reject_a_limpid_datagram_when_it_is_larger_than_a_provider_datagram() {
    let mut bytes = reader_wire::encode(&reader_wire::Message {
        pid: 42,
        window: 1,
        at: NOW,
        kind: Kind::Focus,
    });
    bytes.resize(provider::PROVIDER_MAX + 1, 0);
    assert!(provider::dispatch(&bytes, NOW).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn should_reject_a_reader_when_the_header_pid_is_not_the_kernel_pid_on_linux() {
    assert_eq!(readers::resolve_pid(Some(42), 42), Some(42));
    assert_eq!(readers::resolve_pid(Some(42), 1), None);
    assert_eq!(readers::resolve_pid(None, 42), None);
}

#[cfg(target_os = "macos")]
#[test]
fn should_take_the_header_pid_on_macos() {
    assert_eq!(readers::resolve_pid(None, 5), Some(5));
}

fn stat(pid: i32, comm: &str) -> Stat {
    Stat {
        pid,
        ppid: 1,
        tty: 0,
        starttime: 100 + pid as u64,
        state: ProcState::Sleeping,
        comm: comm.into(),
    }
}

fn configured() -> Vec<Reader> {
    vec![Reader {
        name: "limpid".into(),
        comm: "limpid".into(),
        class: "limpid".into(),
    }]
}

#[test]
fn should_list_a_running_reader_that_never_sent_a_message_as_unattached() {
    let stats = [stat(1, "bash"), stat(2, "limpid"), stat(3, "limpid-helper")];
    let found = readers::discover(&stats, &configured(), |_| true, |_| Some(NOW - 5));
    assert_eq!(
        found,
        [Found {
            pid: 2,
            starttime: 102,
            name: "limpid".into(),
            since: NOW - 5
        }]
    );
    let snapshot = Snapshot::build(&Readers::default(), &found, None);
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(snapshot.rows[0].session, None);
    assert_eq!(snapshot.rows[0].pid, 2);
}

#[test]
fn should_not_list_a_reader_when_another_user_owns_the_process() {
    let stats = [stat(2, "limpid")];
    assert!(readers::discover(&stats, &configured(), |_| false, |_| None).is_empty());
}

#[test]
fn should_match_a_comm_cut_to_fifteen_characters_when_the_configured_comm_is_longer() {
    let long = vec![Reader {
        name: "viewer".into(),
        comm: "a-very-long-viewer".into(),
        class: "x".into(),
    }];
    let stats = [stat(2, "a-very-long-vie")];
    assert_eq!(
        readers::discover(&stats, &long, |_| true, |_| None).len(),
        1
    );
}

#[test]
fn should_list_a_discovered_reader_once_when_it_also_sent_a_message() {
    let mut known = Readers::default();
    known.apply(2, 102, NOW, 1, show("/a.md", "claude", "abc"));
    let found = readers::discover(&[stat(2, "limpid")], &configured(), |_| true, |_| None);
    let snapshot = Snapshot::build(&known, &found, None);
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(snapshot.rows[0].session.as_deref(), Some("abc"));
    assert_eq!(snapshot.rows[0].window, 1);
}

#[test]
fn should_name_reader_rows_from_config_when_two_readers_send() {
    let configured = vec![
        Reader {
            name: "pages".into(),
            comm: "pageview".into(),
            class: "x".into(),
        },
        Reader {
            name: "docs".into(),
            comm: "docview".into(),
            class: "y".into(),
        },
    ];
    let mut known = Readers::default();
    known.apply(2, 102, NOW, 1, show("/a.md", "claude", "abc"));
    known.apply(3, 103, NOW, 1, Kind::Open);
    known.apply(4, 104, NOW, 1, Kind::Open);
    let stats = [stat(2, "pageview"), stat(3, "docview"), stat(4, "other")];
    let found = readers::discover(&stats, &configured, |_| true, |_| None);
    let snapshot = Snapshot::build(&known, &found, None);
    let names: Vec<_> = snapshot
        .rows
        .iter()
        .map(|r| (r.pid, r.name.as_str()))
        .collect();
    assert_eq!(names, [(2, "pages"), (3, "docs"), (4, "reader")]);
}

#[test]
fn should_mark_a_discovered_reader_focused_when_its_pid_is_the_active_window() {
    let found = readers::discover(
        &[stat(2, "limpid"), stat(3, "limpid")],
        &configured(),
        |_| true,
        |_| None,
    );
    let snapshot = Snapshot::build(&Readers::default(), &found, Some(3));
    let focused: Vec<_> = snapshot.rows.iter().map(|r| (r.pid, r.focused)).collect();
    assert_eq!(focused, [(2, false), (3, true)]);
}

fn row(pid: i32, session: Option<&str>) -> Row {
    Row {
        pid,
        window: 1,
        name: "limpid".into(),
        resource: "/r.md".into(),
        title: "R".into(),
        session: session.map(String::from),
        since: NOW,
        focused: pid == 5,
    }
}

#[test]
fn should_put_readers_under_their_target_and_the_rest_in_unattached_readers() {
    use switchboard::{
        Harness,
        model::{live::Target, status::Status},
    };
    let target = |pid: i32, session: &str| Target {
        key: switchboard::process::ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        }
        .into(),
        location: None,
        title: String::new(),
        project: String::new(),
        session: Some(session.into()),
        observed_at: 0,
        status: Status::Idle,
        suspended: false,
        status_since: 0,
        harness: Harness::Claude,
        cwd: None,
        children: 0,
        children_seen: 0,
        place: None,
        provider: None,
        model: None,
        subagents: Vec::new(),
        waiting_on: Vec::new(),
        services: Vec::new(),
        parent: None,
    };
    let targets = [target(1, "a"), target(2, "b")];
    let mut json = json!({"v": 2, "targets": [{"session": "a"}, {"session": "b"}]});
    let snapshot = Snapshot {
        rows: vec![
            row(4, Some("a")),
            row(5, Some("a")),
            row(6, None),
            row(7, Some("gone")),
        ],
    };
    readers::annotate(&mut json, &targets, &snapshot);
    assert_eq!(json["v"], 2);
    let first = json["targets"][0]["readers"].as_array().unwrap();
    assert_eq!(
        first
            .iter()
            .map(|r| r["pid"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [4, 5]
    );
    assert_eq!(first[1]["focused"], true);
    assert_eq!(first[0]["focused"], false);
    assert_eq!(first[0]["name"], "limpid");
    assert_eq!(first[0]["since"], NOW);
    assert_eq!(first[0]["window"], 1);
    assert_eq!(first[0]["resource"], "/r.md");
    assert_eq!(first[0]["title"], "R");
    assert_eq!(json["targets"][1]["readers"], json!([]));
    let loose = json["unattached_readers"].as_array().unwrap();
    assert_eq!(
        loose
            .iter()
            .map(|r| r["pid"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [6, 7]
    );
}

#[test]
fn should_ask_hyprland_to_focus_the_window_by_pid_when_focusing_a_reader() {
    let requests = readers::focus_requests(4242);
    assert!(requests[0].contains("pid:4242"), "{requests:?}");
    assert_eq!(requests[1], "dispatch focuswindow pid:4242");
}

#[test]
fn should_refuse_a_pid_that_is_not_positive_when_focusing_a_reader() {
    assert!(readers::parse_pid("0").is_err());
    assert!(readers::parse_pid("-3").is_err());
    assert!(readers::parse_pid("1; rm").is_err());
    assert_eq!(readers::parse_pid("17").unwrap(), 17);
}

async fn next_kind(events: &mut mpsc::Receiver<Event>) -> EventKind {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap()
        .kind
}

fn start_task() -> (
    mpsc::Sender<Report>,
    mpsc::Receiver<Event>,
    watch::Receiver<Arc<Snapshot>>,
) {
    let (reports_tx, reports) = mpsc::channel(16);
    let (events, events_rx) = mpsc::channel(16);
    let (snapshot_tx, snapshot) = watch::channel(Arc::new(Snapshot::default()));
    tokio::spawn(readers::run(reports, events, snapshot_tx, Vec::new()));
    (reports_tx, events_rx, snapshot)
}

async fn report(reports: &mpsc::Sender<Report>, pid: i32, window: u32, kind: Kind) {
    reports
        .send(Report {
            pid,
            at: NOW,
            window,
            kind,
        })
        .await
        .unwrap();
}

async fn focus_abc(reports: &mpsc::Sender<Report>, pid: i32) {
    report(reports, pid, 1, show("/a.md", "claude", "abc")).await;
    report(reports, pid, 1, Kind::Focus).await;
}

#[tokio::test]
async fn should_send_an_attach_event_when_a_report_names_a_live_process() {
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let (reports, mut events, snapshot) = start_task();
    let pid = child.id() as i32;
    focus_abc(&reports, pid).await;
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(&kind, EventKind::ReaderAttach { pid: p, window: 1, resource, session: Some(s), .. } if *p == pid && s == "abc" && resource == "/a.md"),
        "{kind:?}"
    );
    let mut snapshot = snapshot;
    tokio::time::timeout(
        Duration::from_secs(5),
        snapshot.wait_for(|s| s.rows.iter().any(|r| r.pid == pid && r.window == 1)),
    )
    .await
    .unwrap()
    .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
}

#[tokio::test]
async fn should_detach_immediately_when_the_reader_process_dies() {
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let (reports, mut events, mut snapshot) = start_task();
    let pid = child.id() as i32;
    focus_abc(&reports, pid).await;
    assert!(matches!(
        next_kind(&mut events).await,
        EventKind::ReaderAttach { .. }
    ));
    child.kill().unwrap();
    child.wait().unwrap();
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(kind, EventKind::ReaderDetach { pid: p } if p == pid),
        "{kind:?}"
    );
    tokio::time::timeout(
        Duration::from_secs(5),
        snapshot.wait_for(|s| s.rows.iter().all(|r| r.pid != pid)),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn should_ignore_a_report_when_the_pid_is_not_a_live_process() {
    let (reports, mut events, _) = start_task();
    focus_abc(&reports, i32::MAX).await;
    let own = std::process::id() as i32;
    focus_abc(&reports, own).await;
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(&kind, EventKind::ReaderAttach { pid, .. } if *pid == own),
        "{kind:?}"
    );
}

#[tokio::test]
async fn should_detach_when_a_close_report_arrives_for_the_focused_window() {
    let (reports, mut events, _) = start_task();
    let own = std::process::id() as i32;
    focus_abc(&reports, own).await;
    assert!(matches!(
        next_kind(&mut events).await,
        EventKind::ReaderAttach { .. }
    ));
    report(&reports, own, 1, Kind::Close).await;
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(kind, EventKind::ReaderDetach { pid } if pid == own),
        "{kind:?}"
    );
}

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-readers-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Daemon {
    child: std::process::Child,
    root: PathBuf,
}

impl Daemon {
    fn start(name: &str, config: Option<&str>) -> Self {
        let root = temp(name);
        for dir in ["run", "state", "projects", "sessions"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        if let Some(text) = config {
            std::fs::write(root.join("config"), text).unwrap();
        }
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(Self::env(&root))
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(root.join("stderr")).unwrap())
            .spawn()
            .unwrap();
        let daemon = Self { child, root };
        daemon.wait_for(|| daemon.socket().exists() && daemon.live().is_some());
        daemon
    }

    fn env(root: &Path) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("SWITCHBOARD_RUNTIME_DIR", root.join("run")),
            ("XDG_RUNTIME_DIR", root.join("run")),
            ("SWITCHBOARD_STATE_DIR", root.join("state")),
            ("SWITCHBOARD_LISTEN", "off".into()),
            ("SWITCHBOARD_CONFIG", root.join("config")),
            ("SWITCHBOARD_CLAUDE_PROJECTS", root.join("projects")),
            ("SWITCHBOARD_CLAUDE_SESSIONS", root.join("sessions")),
            ("SWITCHBOARD_CODEX_INDEX", root.join("codex.jsonl")),
            ("SWITCHBOARD_CODEX", "/bin/false".into()),
            ("SWITCHBOARD_HOSTS", root.join("hosts")),
            ("SWITCHBOARD_PROVIDERS", root.join("providers")),
            ("HOME", root.into()),
            ("XDG_CONFIG_HOME", root.into()),
        ]
    }

    fn socket(&self) -> PathBuf {
        self.root.join("run/providers.sock")
    }

    fn wait_for(&self, mut ready: impl FnMut() -> bool) {
        let started = Instant::now();
        while !ready() {
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "not ready in time\n{}",
                self.stderr()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn live(&self) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.root.join("run/live.json")).ok()?).ok()
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(self.root.join("stderr")).unwrap_or_default()
    }

    fn send_json(&self, value: Value) {
        self.send(value.to_string().as_bytes());
    }

    fn send(&self, bytes: &[u8]) {
        let socket = UnixDatagram::unbound().unwrap();
        socket.send_to(bytes, self.socket()).unwrap();
    }

    fn send_limpid(&self, pid: i32, window: u32, kind: Kind) {
        let at = chrono::Utc::now().timestamp_millis();
        self.send(&reader_wire::encode(&reader_wire::Message {
            pid,
            window,
            at,
            kind,
        }));
    }

    fn unattached(&self) -> Vec<Value> {
        self.live()
            .and_then(|live| live["unattached_readers"].as_array().cloned())
            .unwrap_or_default()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let pid = rustix::process::Pid::from_child(&self.child);
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn should_reject_a_datagram_when_its_header_pid_is_not_the_sender_pid() {
    let daemon = Daemon::start("credentials", None);
    daemon.send_limpid(1, 1, Kind::Open);
    let own = std::process::id() as i32;
    daemon.send_limpid(own, 1, Kind::Open);
    daemon.wait_for(|| daemon.unattached().iter().any(|r| r["pid"] == own));
    assert!(daemon.unattached().iter().all(|r| r["pid"] != 1));
}

#[cfg(target_os = "linux")]
fn aider_row(live: &Value) -> Value {
    live["targets"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["session"] == "aider:one"))
        .cloned()
        .unwrap_or(Value::Null)
}

#[cfg(target_os = "linux")]
#[test]
fn should_list_readers_under_their_agent_row_when_a_show_names_its_session() {
    let daemon = Daemon::start("under", None);
    daemon.send_json(json!({"v": 1, "source": "aider", "session_id": "one", "event": "RunStart", "cwd": "/tmp/project"}));
    daemon.wait_for(|| daemon.live().is_some_and(|l| !aider_row(&l).is_null()));
    let own = std::process::id() as i32;
    daemon.send_limpid(own, 1, show("/one.md", "aider", "one"));
    daemon.send_limpid(own, 1, Kind::Focus);
    daemon.wait_for(|| {
        daemon.live().is_some_and(|l| {
            aider_row(&l)["readers"].as_array().is_some_and(|r| {
                r.iter()
                    .any(|r| r["pid"] == own && r["window"] == 1 && r["resource"] == "/one.md")
            })
        })
    });
    assert!(daemon.unattached().is_empty());
    daemon.send_limpid(own, 1, Kind::Close);
    daemon.wait_for(|| {
        daemon
            .live()
            .is_some_and(|l| aider_row(&l)["readers"] == json!([]))
    });
    assert_eq!(daemon.live().unwrap()["v"], 2);
}

#[cfg(target_os = "linux")]
#[test]
fn should_list_a_reader_that_never_sent_a_message_when_its_comm_is_configured() {
    let tool = common::Tool::sleep();
    let config = format!("reader pbview {} pbview\n", tool.comm);
    let daemon = Daemon::start("silent", Some(&config));
    let pty = common::Pty::spawn(&tool, &["300"], &[]);
    daemon.wait_for(|| {
        daemon
            .unattached()
            .iter()
            .any(|r| r["pid"] == pty.pid && r["name"] == "pbview")
    });
    let seen: HashSet<_> = daemon
        .unattached()
        .iter()
        .map(|r| r["focused"].clone())
        .collect();
    assert!(seen.iter().all(Value::is_boolean));
}
