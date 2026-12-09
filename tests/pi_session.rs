mod common;

use std::{
    io::Write,
    path::{Path, PathBuf},
};
use switchboard::{
    Harness, Process, Switchboard,
    backfill::{BackfillRequest, emit},
    model::events::{Action, Event, EventKind, Hook, ToolCall, Usage},
    model::live::LiveView,
    pi::paths,
    process::ProcessKey,
    scan::Scanner,
    settled::{AgentRow, RunRow},
    stored::Stored,
    summary::{self, Ended},
    view::{History, Window, envelope_stored},
};

const SESSION: &str = "019aaaaa-0000-7000-8000-000000000002";
const FILE: &str = "2026-11-05T12-00-00-000Z_019aaaaa-0000-7000-8000-000000000002.jsonl";
const FIXTURE: &str = include_str!("fixtures/pi/session.jsonl");
const KEY: ProcessKey = ProcessKey {
    pid: 42,
    starttime: 7,
    boot: 1,
};
const NOON: i64 = 1_793_880_000_000;

fn dir(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-pi-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn lines() -> Vec<&'static str> {
    FIXTURE.lines().collect()
}

fn write(path: &Path, lines: &[&str]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
}

fn session_file(base: &Path, lines: &[&str]) -> PathBuf {
    let path = base.join("--home-user-project--").join(FILE);
    write(&path, lines);
    path
}

fn backfilled(path: &Path) -> Vec<Event> {
    let request = BackfillRequest {
        harness: switchboard::Harness::Pi,
        key: KEY,
        session: SESSION.into(),
        dir: path.to_path_buf(),
        run: None,
    };
    let mut events = Vec::new();
    emit(&request, &mut |event| events.push(event));
    events
}

fn calls(events: &[Event]) -> Vec<ToolCall> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ToolCallObserved(call) => Some(call.clone()),
            _ => None,
        })
        .collect()
}

fn long_call() -> ToolCall {
    ToolCall {
        session: SESSION.into(),
        writer: String::new(),
        id: "toolu_long".into(),
        start: NOON + 10_000,
        end: NOON + 250_000,
        command: "cargo test --workspace".into(),
        description: String::new(),
        category: "cargo test".into(),
    }
}

#[test]
fn should_keep_only_user_and_assistant_prose_when_digesting_a_pi_session() {
    let path = session_file(&dir("digest"), &lines());
    let text = summary::digest(Harness::Pi, &path).unwrap();
    assert!(
        text.starts_with("User: Please make the history writer retry"),
        "{text}"
    );
    assert!(text.contains("Assistant: I will run the suite first"));
    assert!(text.contains("Assistant: Added a bounded retry"));
    for absent in [
        "private reasoning",
        "secret tool output",
        "cargo test",
        "expert coding assistant",
        "fn write",
        "extension context",
    ] {
        assert!(!text.contains(absent), "{absent} leaked into the digest");
    }
}

#[tokio::test]
async fn should_store_and_serve_a_summary_when_a_pi_session_ends() {
    let mut env = common::env::lock();
    let root = dir("summary");
    let sessions = root.join("sessions");
    session_file(&sessions, &lines());
    // SAFETY: `env` keeps other tests from changing the environment, and summarize awaits its
    // spawn_blocking reads before `env` drops.
    unsafe { env.set("SWITCHBOARD_PI_SESSIONS", &sessions) };
    let store = root.join("summaries");
    let job = Ended {
        session: SESSION.into(),
        harness: Harness::Pi,
        cwd: Some("/home/user/project".into()),
    };
    let command = "grep -c 'history writer retry' > seen-prompt; printf '{\"name\":\"Retry writes\",\"description\":\"%s\"}' \"$SWITCHBOARD_HARNESS\"";
    let record = summary::summarize(command, &job, &store, false)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (record.name.as_str(), record.description.as_str()),
        ("Retry writes", "pi")
    );
    assert_eq!(
        std::fs::read_to_string(store.join("seen-prompt"))
            .unwrap()
            .trim(),
        "1"
    );
    assert_eq!(
        summary::served(&store)["sessions"][SESSION]["name"],
        "Retry writes"
    );
}

#[test]
fn should_find_the_session_file_when_it_sits_under_another_cwd_or_directly_in_the_base() {
    let base = dir("paths");
    let nested = session_file(&base, &lines());
    assert_eq!(
        paths::transcript(&base, SESSION, Some(Path::new("/home/user/project"))),
        Some(nested.clone())
    );
    assert_eq!(
        paths::transcript(&base, SESSION, Some(Path::new("/elsewhere"))),
        Some(nested.clone())
    );
    assert_eq!(paths::transcript(&base, SESSION, None), Some(nested));
    assert_eq!(paths::transcript(&base, "000000000002", None), None);
    assert_eq!(paths::transcript(&base, "missing", None), None);
    let flat = dir("paths-flat");
    write(&flat.join(FILE), &lines());
    assert_eq!(
        paths::transcript(&flat, SESSION, Some(Path::new("/home/user/project"))),
        Some(flat.join(FILE))
    );
}

#[test]
fn should_emit_only_long_bash_calls_with_their_command_when_backfilling_a_pi_session() {
    let path = session_file(&dir("backfill-calls"), &lines());
    assert_eq!(calls(&backfilled(&path)), [long_call()]);
}

#[test]
fn should_emit_usage_keyed_like_the_extension_when_backfilling_a_pi_session() {
    let path = session_file(&dir("backfill-usage"), &lines());
    let mut usage: Vec<Usage> = backfilled(&path)
        .into_iter()
        .filter_map(|event| match event.kind {
            EventKind::Usage(usage) => Some(usage),
            _ => None,
        })
        .collect();
    usage.sort_by(|a, b| a.message.cmp(&b.message));
    let ids: Vec<_> = usage.iter().map(|u| u.message.as_str()).collect();
    assert_eq!(ids, ["msg_one", "msg_three", "msg_two", "pi-1793880315000"]);
    let first = &usage[0];
    assert_eq!(
        (first.session.as_str(), first.at, first.tokens),
        (SESSION, NOON + 4_000, [1200, 340, 800, 50])
    );
    assert_eq!(
        (
            first.model.as_str(),
            first.provider.as_deref(),
            first.cost_micros
        ),
        ("claude-sonnet-4-5", Some("anthropic"), Some(3200))
    );
    assert_eq!(usage[3].provider.as_deref(), Some("openrouter"));
}

fn live_view(cwd: &str) -> LiveView {
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Pi,
        cwd: Some(cwd.into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 7,
        boot: 1,
        parent: None,
    };
    let key = process.process_key();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
    board.apply(Event {
        at: 2,
        kind: EventKind::Hook(Hook {
            key: Some(key.into()),
            session: SESSION.into(),
            writer: String::new(),
            correlation: None,
            action: Action::RunStart,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    });
    LiveView::new(&board, 1, 2)
}

#[test]
fn should_emit_a_call_once_it_closes_and_request_a_backfill_when_scanning_a_live_pi_session() {
    let base = dir("scan");
    let lines = lines();
    let path = session_file(&base, &lines[..5]);
    let view = live_view("/home/user/project");
    let mut scanner = Scanner::default();
    assert!(calls(&scanner.pi(&base, &view.targets, NOON + 5_000)).is_empty());
    let requests = scanner.take_backfills();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        (requests[0].key, requests[0].dir.as_path()),
        (KEY, path.as_path())
    );
    write(&path, &lines[5..]);
    let at = NOON + 360_000;
    assert_eq!(calls(&scanner.pi(&base, &view.targets, at)), [long_call()]);
    assert!(calls(&scanner.pi(&base, &view.targets, at)).is_empty());
    assert!(scanner.take_backfills().is_empty());
}

#[test]
fn should_leave_lines_written_before_first_sight_to_the_backfill_when_scanning_a_live_pi_session() {
    let base = dir("scan-old");
    session_file(&base, &lines());
    let view = live_view("/elsewhere");
    let mut scanner = Scanner::default();
    assert!(calls(&scanner.pi(&base, &view.targets, NOON + 360_000)).is_empty());
    assert!(calls(&scanner.pi(&base, &view.targets, NOON + 370_000)).is_empty());
    assert_eq!(scanner.take_backfills().len(), 1);
}

#[test]
fn should_show_a_backfilled_pi_call_in_the_session_lane_when_the_dashboard_is_built() {
    let path = session_file(&dir("view"), &lines());
    let mut stored = Stored::default();
    stored.agents.push(AgentRow {
        key: KEY.into(),
        harness: "pi".into(),
        project: "project".into(),
        title: "History writer retry".into(),
        session: Some(SESSION.into()),
        observed_at: NOON,
        ended_at: None,
        cwd: None,
        parent: None,
    });
    stored.runs.push(RunRow {
        key: KEY.into(),
        session: SESSION.into(),
        start: NOON,
        end: NOON + 320_000,
        status: 1,
    });
    stored.tool_calls = calls(&backfilled(&path));
    let window = Window {
        day: "test".into(),
        start: NOON,
        end: NOON + 3_600_000,
    };
    let history = History {
        version: 1,
        generated_at: NOON + 400_000,
        agents: Vec::new(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let data = envelope_stored(history, &window, &stored);
    assert_eq!(
        data["lanes"][0]["tool_calls"],
        serde_json::json!([[10_000, 240_000, "cargo test", "cargo test --workspace", ""]])
    );
}
