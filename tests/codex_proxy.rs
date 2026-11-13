use switchboard::model::status::Status;
use switchboard::{
    Harness, codex,
    model::events::{Action, EventKind},
    model::live::{LiveView, Target},
    process::ProcessKey,
};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::sync::{mpsc, watch};

static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn should_spawn_the_read_only_proxy_and_forward_turn_evidence() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("switchboard-codex-proxy-{}", std::process::id()));
    let sock_dir = dir.join("app-server-control");
    std::fs::create_dir_all(&sock_dir).unwrap();
    std::fs::write(sock_dir.join("app-server-control.sock"), b"").unwrap();
    let argv = dir.join("argv");
    let script = dir.join("codex");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" > '{}'\nread init\nprintf '%s\\n' '{{\"id\":1,\"result\":{{}}}}'\nread done\nprintf '%s\\n' '{{\"method\":\"turn/completed\",\"params\":{{\"threadId\":\"thread-1\",\"turn\":{{\"id\":\"turn-1\",\"status\":\"completed\",\"items\":[],\"completedAt\":1700000020}}}}}}'\nsleep 30\n",
            argv.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    unsafe {
        std::env::set_var("SWITCHBOARD_CODEX", &script);
        std::env::set_var("CODEX_HOME", &dir);
    }
    let target = Target {
        key: ProcessKey {
            pid: 42,
            starttime: 7,
            boot: 1,
        }.into(),
        location: Some(switchboard::model::location::Location::Tty(1)),
        title: String::new(),
        project: String::new(),
        session: Some("thread-1".into()),
        observed_at: 0,
        status: Status::Working,
        suspended: false,
        status_since: 0,
        harness: Harness::Codex,
        cwd: None,
        children: 0,
        children_seen: 0,
        place: None,
    };
    let (views_tx, views) = watch::channel(Arc::new(LiveView {
        targets: vec![target],
        ..LiveView::default()
    }));
    let (tx, mut rx) = mpsc::channel(8);
    let task = tokio::spawn(codex::run(views, tx));
    let event = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let EventKind::Hook(hook) = event.kind else { panic!() };
    assert_eq!(hook.action, Action::RunEnd);
    assert_eq!(std::fs::read_to_string(&argv).unwrap().trim(), "app-server proxy");
    task.abort();
    drop(views_tx);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test(start_paused = true)]
#[allow(clippy::await_holding_lock)]
async fn should_back_off_and_stop_when_the_binary_is_missing_and_the_receiver_closes() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("switchboard-codex-missing-{}", std::process::id()));
    let sock_dir = dir.join("app-server-control");
    std::fs::create_dir_all(&sock_dir).unwrap();
    std::fs::write(sock_dir.join("app-server-control.sock"), b"").unwrap();
    unsafe {
        std::env::set_var("SWITCHBOARD_CODEX", dir.join("no-such-codex"));
        std::env::set_var("CODEX_HOME", &dir);
    }
    let target = Target {
        key: ProcessKey {
            pid: 42,
            starttime: 7,
            boot: 1,
        }.into(),
        location: Some(switchboard::model::location::Location::Tty(1)),
        title: String::new(),
        project: String::new(),
        session: Some("thread-1".into()),
        observed_at: 0,
        status: Status::Working,
        suspended: false,
        status_since: 0,
        harness: Harness::Codex,
        cwd: None,
        children: 0,
        children_seen: 0,
        place: None,
    };
    let (_views_tx, views) = watch::channel(Arc::new(LiveView {
        targets: vec![target],
        ..LiveView::default()
    }));
    let (tx, rx) = mpsc::channel(8);
    let task = tokio::spawn(codex::run(views, tx));
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert!(!task.is_finished());
    drop(rx);
    tokio::time::timeout(Duration::from_secs(120), task).await.unwrap().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}
