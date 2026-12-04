mod common;

use std::{io::Write, sync::Arc, time::Duration};
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, Event, EventKind, Hook},
    model::live::LiveView,
    scan,
};
use tokio::sync::{Notify, mpsc, watch};

fn hook(key: switchboard::process::ProcessKey, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key.into()),
            session: "session".into(),
            writer: "".into(),
            correlation: Some("call".into()),
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn is_clear(event: &Event) -> bool {
    matches!(&event.kind, EventKind::Hook(h) if h.action == Action::AttentionClear)
}

async fn first_clear_after(env: &mut common::env::Env, waiting: bool) -> Duration {
    let dir = common::scratch_dir(format!(
        "switchboard-scan-waiting-{waiting}-{}",
        std::process::id()
    ));
    let project = dir.join("projects/-tmp-project");
    std::fs::create_dir_all(&project).unwrap();
    let transcript = project.join("session.jsonl");
    std::fs::write(
        &transcript,
        "{\"type\":\"ai-title\",\"aiTitle\":\"Title\",\"sessionId\":\"session\"}\n",
    )
    .unwrap();
    // SAFETY: nothing in this binary reads the environment outside std, and `env` keeps other
    // tests from changing it. scan::run reads these once on entry; the spawn_blocking scan an
    // aborted run may leave behind reads only files, never the environment.
    unsafe {
        env.set("SWITCHBOARD_CLAUDE_PROJECTS", dir.join("projects"));
        env.set("SWITCHBOARD_CLAUDE_SESSIONS", dir.join("sessions"));
        env.set(
            "SWITCHBOARD_CODEX_INDEX",
            dir.join("codex/session_index.jsonl"),
        );
    }
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    };
    let key = process.process_key();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
    board.apply(hook(key, Action::RunStart, 2));
    if waiting {
        board.apply(hook(key, Action::AttentionRaise, 3));
    }
    let view = LiveView::new(&board, 1, 4);
    let expected = if waiting {
        Status::Permission
    } else {
        Status::Working
    };
    assert_eq!(view.targets[0].status, expected);
    let (_views_tx, views) = watch::channel(Arc::new(view));
    let (tx, mut rx) = mpsc::channel(256);
    let (backfills, _backfills_rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(scan::run(views, tx, Arc::new(Notify::new()), backfills));
    loop {
        let event = rx.recv().await.unwrap();
        if matches!(event.kind, EventKind::Named { .. }) {
            break;
        }
    }
    let record = serde_json::json!({"type":"user",
        "timestamp": chrono::Utc::now().timestamp_millis() - 1,
        "message":{"content":[{"type":"tool_result", "tool_use_id":"call"}]}});
    writeln!(
        std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript)
            .unwrap(),
        "{record}"
    )
    .unwrap();
    let started = tokio::time::Instant::now();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(60), rx.recv())
            .await
            .unwrap()
            .unwrap();
        if is_clear(&event) {
            break;
        }
    }
    task.abort();
    started.elapsed()
}

#[tokio::test(start_paused = true)]
async fn should_scan_transcripts_on_the_next_poll_when_a_claude_session_is_waiting() {
    let mut env = common::env::lock();
    let waiting = first_clear_after(&mut env, true).await;
    assert!(
        waiting <= Duration::from_secs(6),
        "waiting session cleared after {waiting:?}"
    );
    let working = first_clear_after(&mut env, false).await;
    assert!(
        working >= Duration::from_secs(15),
        "working session cleared after {working:?}"
    );
}
