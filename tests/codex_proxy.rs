use switchboard::{
    Harness, codex,
    events::{Action, EventKind},
    live::{LiveView, Target},
    process::ProcessKey,
};
use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};
use tokio::sync::{mpsc, watch};

#[tokio::test]
async fn should_spawn_the_read_only_proxy_and_forward_turn_evidence() {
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
        },
        tty: 1,
        title: String::new(),
        project: String::new(),
        session: Some("thread-1".into()),
        observed_at: 0,
        status: 1,
        status_since: 0,
        harness: Harness::Codex,
        cwd: None,
        children: 0,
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
