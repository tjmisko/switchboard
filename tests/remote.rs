mod common;

use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc, time::Duration};
use switchboard::{
    federation::{Hosts, Line},
    model::events::Place,
    remote::{self, Msg},
};
use tokio::{
    process::Command,
    sync::{mpsc, oneshot, watch},
};

const BOOT: &str = "00000000000000000000000000000001";

fn snapshot_text(version: u64, pid: i64) -> String {
    json!({"v": 2, "version": version, "hostname": "box", "publisher_pid": 9, "publisher_started": 50,
        "publisher_boot": BOOT, "forced": true, "targets": [{"pid": pid, "starttime": 100, "boot": BOOT, "title": "t",
        "project": "p", "status": 3, "observed_at": 1}]})
    .to_string()
}

fn shell(script: &str) -> Command {
    let mut command = Command::new("sh");
    command.arg("-c").arg(script);
    command
}

async fn collect(script: &str, expect: usize) -> (u64, Vec<Msg>) {
    let (tx, mut rx) = mpsc::channel(16);
    let count = remote::session("alpha", shell(script), &tx).await.unwrap();
    drop(tx);
    let mut out = Vec::new();
    while let Some(m) = rx.recv().await {
        out.push(m);
    }
    assert_eq!(out.len(), expect);
    (count, out)
}

#[tokio::test]
async fn should_forward_each_complete_line_when_the_child_streams_snapshots() {
    let script = format!(
        "printf '%s\\n' '{}' '{}'",
        snapshot_text(1, 42),
        snapshot_text(2, 42)
    );
    let (count, _) = collect(&script, 2).await;
    assert_eq!(count, 2);
}

#[tokio::test]
async fn should_drop_the_partial_line_when_the_host_drops_mid_line() {
    let script = format!(
        "printf '%s\\n' '{}'; printf '{{\"v\":2,\"vers'",
        snapshot_text(1, 42)
    );
    let (count, _) = collect(&script, 1).await;
    assert_eq!(count, 1);
}

#[tokio::test]
async fn should_skip_garbage_lines_when_they_precede_a_valid_snapshot() {
    let script = format!(
        "printf 'garbage\\n\\n{{\"v\":1}}\\n%s\\n' '{}'",
        snapshot_text(1, 42)
    );
    let (count, _) = collect(&script, 1).await;
    assert_eq!(count, 1);
}

#[tokio::test]
async fn should_skip_an_oversized_line_when_a_valid_snapshot_follows() {
    let script = format!(
        "head -c 2000000 /dev/zero | tr '\\0' x; printf '\\n%s\\n' '{}'",
        snapshot_text(1, 42)
    );
    let (count, _) = collect(&script, 1).await;
    assert_eq!(count, 1);
}

#[tokio::test]
async fn should_report_an_error_when_the_transport_binary_is_missing() {
    let (tx, _rx) = mpsc::channel(1);
    let result = remote::session("alpha", Command::new("/nonexistent/ssh"), &tx).await;
    assert!(result.is_err());
}

#[tokio::test]
async fn should_end_the_session_quietly_when_the_child_exits_without_output() {
    let (count, _) = collect("exit 255", 0).await;
    assert_eq!(count, 0);
}

#[tokio::test]
async fn should_mark_the_host_down_when_the_session_ends() {
    let (tx, mut rx) = mpsc::channel(16);
    let task = tokio::spawn(remote::subscribe("alpha".into(), tx, || {
        Ok(shell("exit 1"))
    }));
    let message = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(message, Msg::Down { host, .. } if host == "alpha"));
    task.abort();
}

#[test]
fn should_double_the_backoff_up_to_the_cap_when_reconnects_keep_failing() {
    let mut wait = Duration::from_secs(1);
    let mut seen = Vec::new();
    for _ in 0..8 {
        seen.push(wait.as_secs());
        wait = remote::next_backoff(wait);
    }
    assert_eq!(seen, [1, 2, 4, 8, 16, 30, 30, 30]);
}

#[test]
fn should_build_a_batch_mode_ssh_command_when_subscribing_to_a_host() {
    let keys = key_dir("batch", &["alpha"]);
    let command = remote::ssh_command("alpha", &keys).unwrap();
    let std = command.as_std();
    assert_eq!(std.get_program(), "ssh");
    let args: Vec<String> = std
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.windows(2).any(|w| w == ["-o", "BatchMode=yes"]));
    assert!(args.contains(&"-T".to_owned()));
    assert_eq!(
        &args[args.len() - 4..],
        [
            "--",
            "alpha",
            format!("~/.local/bin/{}", switchboard::config::NAME).as_str(),
            "stream"
        ]
    );
}

fn key_dir(case: &str, hosts: &[&str]) -> std::path::PathBuf {
    let dir = common::scratch(format!(
        "switchboard-remote-keys-{}-{case}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for host in hosts {
        std::fs::write(dir.join(format!("switchboard_{host}")), "key").unwrap();
    }
    dir
}

#[cfg(unix)]
fn remote_args(host: &str) -> Vec<String> {
    let keys = key_dir("args", &[host]);
    let command = remote::ssh_command(host, &keys).unwrap();
    let args: Vec<String> = command
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let at = args.iter().position(|a| a == host).unwrap();
    args[at + 1..].to_vec()
}

#[cfg(unix)]
fn run_remote_through_sh(case: &str, home_leaf: &str) -> std::process::Output {
    let root = common::scratch(format!(
        "switchboard-remote-sh-{}-{case}",
        std::process::id()
    ));
    let home = root.join(home_leaf);
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let path = bin.join("switchboard");
    std::fs::write(&path, "#!/bin/sh\necho \"ran $*\"\n").unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let output = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(remote_args("alpha").join(" "))
        .env_clear()
        .env("HOME", &home)
        .env("PATH", "/nonexistent")
        .output()
        .unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    output
}

#[cfg(unix)]
#[test]
fn should_run_the_installed_binary_through_the_remote_shell_when_path_lacks_it() {
    let output = run_remote_through_sh("plain", "home");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ran stream\n");
}

#[cfg(unix)]
#[test]
fn should_expand_the_home_directory_when_it_contains_a_space() {
    let output = run_remote_through_sh("space", "with space");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "ran stream\n");
}

#[test]
fn should_keep_the_host_after_the_option_terminator_when_the_host_looks_like_an_option() {
    let keys = key_dir("option", &["-oProxyCommand=x"]);
    let command = remote::ssh_command("-oProxyCommand=x", &keys).unwrap();
    let args: Vec<String> = command
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let dashes = args.iter().position(|a| a == "--").unwrap();
    assert_eq!(args[dashes + 1], "-oProxyCommand=x");
    assert_eq!(
        &args[args.len() - 2..],
        [
            format!("~/.local/bin/{}", switchboard::config::NAME).as_str(),
            "stream"
        ]
    );
}

#[test]
fn should_pass_the_dedicated_key_before_the_option_terminator_when_the_key_exists() {
    let keys = key_dir("dedicated", &["alpha"]);
    let command = remote::ssh_command("alpha", &keys).unwrap();
    let args: Vec<String> = command
        .as_std()
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let dashes = args.iter().position(|a| a == "--").unwrap();
    let key = keys
        .join("switchboard_alpha")
        .to_string_lossy()
        .into_owned();
    let before = &args[..dashes];
    assert!(before.windows(2).any(|w| w == ["-i", key.as_str()]));
    assert!(before.windows(2).any(|w| w == ["-o", "IdentitiesOnly=yes"]));
}

#[test]
fn should_refuse_to_build_a_command_when_the_key_is_missing() {
    let keys = key_dir("missing", &["beta"]);
    let reason = remote::ssh_command("alpha", &keys).unwrap_err();
    assert!(reason.contains("switchboard_alpha"));
    assert!(reason.contains("docs/federation.md"));
}

#[tokio::test]
async fn should_report_down_without_spawning_when_the_key_is_missing() {
    let keys = key_dir("nospawn", &[]);
    let spawned = keys.join("spawned");
    let marker = spawned.clone();
    let (tx, mut rx) = mpsc::channel(16);
    let task = tokio::spawn(remote::subscribe("alpha".into(), tx, move || {
        remote::ssh_command("alpha", &keys)?;
        Ok(shell(&format!("touch {}", marker.display())))
    }));
    let message = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    task.abort();
    assert!(matches!(message, Msg::Down { host, .. } if host == "alpha"));
    assert!(!spawned.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn should_use_the_key_on_retry_when_it_appears_after_a_failed_attempt() {
    let keys = key_dir("retry", &[]);
    let fake = keys.join("fake-ssh");
    let record = keys.join("argv");
    std::fs::write(
        &fake,
        format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n", record.display()),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let dir = keys.clone();
    let (tx, mut rx) = mpsc::channel(16);
    let task = tokio::spawn(remote::subscribe("alpha".into(), tx, move || {
        let real = remote::ssh_command("alpha", &dir)?;
        let mut command = Command::new(&fake);
        command.args(real.as_std().get_args());
        Ok(command)
    }));
    let first = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(first, Msg::Down { .. }));
    assert!(!record.exists());
    std::fs::write(keys.join("switchboard_alpha"), "key").unwrap();
    let second = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    task.abort();
    assert!(matches!(second, Msg::Down { .. }));
    let argv = std::fs::read_to_string(&record).unwrap();
    assert!(
        argv.contains(
            &keys
                .join("switchboard_alpha")
                .to_string_lossy()
                .into_owned()
        )
    );
}

fn hub() -> (
    mpsc::Sender<Msg>,
    watch::Receiver<Arc<switchboard::federation::RemoteView>>,
) {
    let (tx, rx) = mpsc::channel(16);
    let (out, view) = watch::channel(Arc::default());
    tokio::spawn(remote::run(
        Hosts::new(&["alpha".to_owned()]),
        true,
        rx,
        out,
    ));
    (tx, view)
}

async fn settle(
    view: &mut watch::Receiver<Arc<switchboard::federation::RemoteView>>,
    ok: impl Fn(&switchboard::federation::RemoteView) -> bool,
) {
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if ok(&view.borrow_and_update()) {
                return;
            }
            view.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
}

fn parsed(version: u64, pid: i64) -> Line {
    switchboard::federation::parse_line(snapshot_text(version, pid).as_bytes()).unwrap()
}

#[tokio::test]
async fn should_publish_a_bound_row_with_its_local_place_when_the_hub_has_all_inputs() {
    let (tx, mut view) = hub();
    tx.send(Msg::Line {
        host: "alpha".into(),
        line: parsed(1, 42),
    })
    .await
    .unwrap();
    let place = Place {
        workspace: 2,
        x: 1,
        y: 1,
        tab: 0,
        col: 0,
        row: 0,
    };
    tx.send(Msg::Panes(HashMap::from([((7, 1, 3), Some(place))])))
        .await
        .unwrap();
    let (reply, answer) = oneshot::channel();
    let value = format!("box:boot:{BOOT}:pid:42:start:100");
    tx.send(Msg::Bind {
        value,
        pane: (7, 1, 3),
        reply,
    })
    .await
    .unwrap();
    assert_eq!(answer.await.unwrap(), Ok(()));
    settle(&mut view, |v| {
        v.rows.len() == 1 && v.rows[0].place == Some(place)
    })
    .await;
    let row = view.borrow().rows[0].clone();
    assert_eq!(row.json["navigable"], true);
    assert_eq!(row.json["stale"], false);
}

#[tokio::test]
async fn should_refuse_the_bind_when_the_host_is_unknown() {
    let (tx, _view) = hub();
    tx.send(Msg::Line {
        host: "alpha".into(),
        line: parsed(1, 42),
    })
    .await
    .unwrap();
    let (reply, answer) = oneshot::channel();
    let value = format!("stranger:boot:{BOOT}:pid:42:start:100");
    tx.send(Msg::Bind {
        value,
        pane: (7, 1, 3),
        reply,
    })
    .await
    .unwrap();
    assert_eq!(answer.await.unwrap(), Err("unknown host".into()));
}

#[tokio::test]
async fn should_mark_rows_stale_when_the_hub_hears_the_host_went_down() {
    let (tx, mut view) = hub();
    tx.send(Msg::Line {
        host: "alpha".into(),
        line: parsed(1, 42),
    })
    .await
    .unwrap();
    settle(&mut view, |v| v.rows.len() == 1 && !v.rows[0].stale).await;
    tx.send(Msg::Down {
        host: "alpha".into(),
        reason: "gone".into(),
    })
    .await
    .unwrap();
    settle(&mut view, |v| v.rows.len() == 1 && v.rows[0].stale).await;
}

#[tokio::test]
async fn should_carry_snapshots_end_to_end_when_a_child_runs_switchboard_stream() {
    let dir = common::scratch(format!("switchboard-loopback-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let me = switchboard::process::key_for_pid(std::process::id() as i32).unwrap();
    let view: Value = json!({"v": 2, "version": 7, "generated_at": 1, "omitted": 0,
        "publisher_pid": me.pid, "publisher_started": me.starttime,
        "publisher_boot": format!("{:032x}", me.boot),
        "targets": [{"pid": 42, "starttime": 100, "boot": BOOT, "title": "t", "project": "p", "status": 2, "observed_at": 1}]});
    std::fs::write(dir.join("live.json"), view.to_string()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_switchboard"));
    command
        .arg("stream")
        .env("SWITCHBOARD_RUNTIME_DIR", &dir)
        .env("SSH_ORIGINAL_COMMAND", "switchboard stream")
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS");
    let (tx, mut rx) = mpsc::channel(4);
    let task = tokio::spawn(async move { remote::session("alpha", command, &tx).await });
    let message = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    task.abort();
    let Msg::Line {
        host,
        line: Line::Snapshot {
            snapshot, hostname, ..
        },
    } = message
    else {
        panic!("expected a snapshot");
    };
    assert_eq!(host, "alpha");
    assert_eq!(snapshot.version, 7);
    assert_eq!(snapshot.rows[0].pid, 42);
    assert_eq!(hostname, Some(switchboard::stream::hostname()));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_exit_with_an_error_when_the_daemon_is_not_running() {
    let dir = common::scratch(format!("switchboard-nodaemon-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .arg("stream")
        .env("SWITCHBOARD_RUNTIME_DIR", &dir)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn ended_eof(accepted: u64) -> remote::Ending {
    remote::Ending::Eof { accepted }
}

#[test]
fn should_name_the_cause_when_ssh_reports_it_on_stderr() {
    let key = "~/.ssh/switchboard_alpha";
    let refused = "ssh: connect to host alpha port 22: Connection refused";
    let timed_out = "ssh: connect to host alpha port 22: Connection timed out";
    let cases = [
        (
            Some(255),
            "alpha: Permission denied (publickey).",
            format!("ssh refused the key: is {key}.pub in alpha's authorized_keys?"),
        ),
        (
            Some(255),
            "Host key verification failed.",
            "alpha is not in known_hosts: ssh to it once by hand".into(),
        ),
        (
            Some(255),
            "ssh: Could not resolve hostname alpha: Name or service not known",
            "cannot resolve alpha".into(),
        ),
        (Some(255), refused, format!("cannot reach alpha: {refused}")),
        (
            Some(255),
            timed_out,
            format!("cannot reach alpha: {timed_out}"),
        ),
        (
            Some(1),
            "Switchboard daemon is not running",
            "the Switchboard daemon is not running on alpha".into(),
        ),
        (
            Some(1),
            "switchboard daemon is not running",
            "the Switchboard daemon is not running on alpha".into(),
        ),
        (
            Some(127),
            "bash: /home/u/.local/bin/switchboard: No such file or directory",
            "Switchboard is not installed on alpha".into(),
        ),
        (
            Some(127),
            "sh: switchboard: command not found",
            "Switchboard is not installed on alpha".into(),
        ),
        (Some(3), "boom", "ssh exited with status 3: boom".into()),
        (Some(3), "", "ssh exited with status 3".into()),
        (None, "", "ssh was killed by a signal".into()),
        (None, "boom", "ssh was killed by a signal: boom".into()),
    ];
    for (status, stderr, want) in cases {
        assert_eq!(
            remote::down_reason("alpha", &ended_eof(0), status, stderr),
            want,
            "{stderr}"
        );
    }
}

#[test]
fn should_name_the_cause_when_the_session_ends_without_ssh_saying_why() {
    let reason = |ending, stderr| remote::down_reason("alpha", &ending, Some(0), stderr);
    assert_eq!(
        reason(remote::Ending::Silent { accepted: 0 }, ""),
        "alpha went silent for 35s"
    );
    assert_eq!(
        reason(
            remote::Ending::Silent { accepted: 0 },
            "Permission denied (publickey)"
        ),
        "alpha went silent for 35s"
    );
    assert_eq!(reason(ended_eof(4), ""), "stream from alpha ended");
    assert_eq!(
        reason(remote::Ending::Spawn("nope".into()), ""),
        "cannot start ssh: nope"
    );
}

#[test]
fn should_name_not_installed_only_when_the_missing_file_is_switchboard() {
    let reason = remote::down_reason(
        "alpha",
        &ended_eof(0),
        Some(127),
        "bash: /x/other: No such file or directory",
    );
    assert_eq!(
        reason,
        "ssh exited with status 127: bash: /x/other: No such file or directory"
    );
}

#[tokio::test]
async fn should_count_accepted_lines_when_the_session_goes_silent_after_streaming() {
    let (tx, mut rx) = mpsc::channel(4);
    let command = fake_ssh(
        "silent",
        "echo '{\"v\":2,\"heartbeat\":true,\"forced\":true}'\nexec sleep 30",
    );
    let ended =
        remote::session_report_within("alpha", command, &tx, Duration::from_millis(500)).await;
    assert!(matches!(
        ended.ending,
        remote::Ending::Silent { accepted: 1 }
    ));
    assert_eq!(ended.accepted(), 1);
    assert!(rx.try_recv().is_ok());
}

#[test]
fn should_keep_the_last_nonempty_line_without_control_characters_when_capping_stderr() {
    assert_eq!(
        remote::last_line(b"first\n\x1b[31mred\x07 text\r\n\n  \n"),
        "[31mred text"
    );
    assert_eq!(remote::last_line(b""), "");
    assert_eq!(remote::last_line("x".repeat(500).as_bytes()).len(), 200);
}

fn fake_ssh(case: &str, body: &str) -> Command {
    let dir = common::scratch(format!(
        "switchboard-remote-fake-{}-{case}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ssh");
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    let mut command = Command::new("sh");
    command.arg(path);
    command
}

#[tokio::test]
async fn should_capture_the_last_stderr_line_and_exit_status_when_ssh_fails() {
    let (tx, _rx) = mpsc::channel(4);
    let command = fake_ssh(
        "fail",
        "echo 'warning one' >&2\necho 'alpha: Permission denied (publickey).' >&2\nexit 255",
    );
    let ended = remote::session_report("alpha", command, &tx).await;
    assert_eq!(ended.status, Some(255));
    assert_eq!(ended.stderr, "alpha: Permission denied (publickey).");
    let reason = remote::down_reason("alpha", &ended.ending, ended.status, &ended.stderr);
    assert!(reason.starts_with("ssh refused the key"));
}

#[tokio::test]
async fn should_not_block_ssh_when_stderr_is_far_larger_than_the_pipe() {
    let (tx, _rx) = mpsc::channel(4);
    let command = fake_ssh(
        "flood",
        "head -c 1000000 /dev/zero | tr '\\0' e >&2\necho >&2\necho tail >&2\nexit 1",
    );
    let ended = tokio::time::timeout(
        Duration::from_secs(10),
        remote::session_report("alpha", command, &tx),
    )
    .await
    .unwrap();
    assert_eq!(ended.stderr, "tail");
    assert_eq!(ended.status, Some(1));
}

#[tokio::test]
async fn should_send_the_descriptive_reason_when_a_fake_ssh_fails_under_subscribe() {
    let (tx, mut rx) = mpsc::channel(4);
    let task = tokio::spawn(remote::subscribe("alpha".into(), tx, || {
        Ok(fake_ssh(
            "subscribe",
            "echo 'ssh: Could not resolve hostname alpha' >&2\nexit 255",
        ))
    }));
    let message = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    task.abort();
    let Msg::Down { reason, .. } = message else {
        panic!("not a Down")
    };
    assert_eq!(reason, "cannot resolve alpha", "reason");
}

#[tokio::test]
async fn should_publish_each_host_with_its_reason_when_the_hub_sees_down_then_line() {
    let (tx, mut view) = hub();
    settle(&mut view, |v| {
        v.hosts.len() == 1 && v.hosts[0].name == "alpha"
    })
    .await;
    tx.send(Msg::Down {
        host: "alpha".into(),
        reason: "cannot resolve alpha".into(),
    })
    .await
    .unwrap();
    settle(&mut view, |v| {
        !v.hosts[0].up
            && v.hosts[0].reason.as_deref() == Some("cannot resolve alpha")
            && v.hosts[0].since > 0
    })
    .await;
    let down_since = view.borrow().hosts[0].since;
    let revision = view.borrow().revision;
    tx.send(Msg::Line {
        host: "alpha".into(),
        line: parsed(1, 42),
    })
    .await
    .unwrap();
    settle(&mut view, |v| v.hosts[0].up && v.hosts[0].reason.is_none()).await;
    assert!(view.borrow().revision > revision);
    assert!(view.borrow().hosts[0].since >= down_since);
}

#[tokio::test]
async fn should_bump_the_revision_when_only_the_reason_changes() {
    let (tx, mut view) = hub();
    tx.send(Msg::Down {
        host: "alpha".into(),
        reason: "one".into(),
    })
    .await
    .unwrap();
    settle(&mut view, |v| {
        v.hosts
            .first()
            .is_some_and(|h| h.reason.as_deref() == Some("one"))
    })
    .await;
    let revision = view.borrow().revision;
    tx.send(Msg::Down {
        host: "alpha".into(),
        reason: "two".into(),
    })
    .await
    .unwrap();
    settle(&mut view, |v| v.hosts[0].reason.as_deref() == Some("two")).await;
    assert!(view.borrow().revision > revision);
}

fn unforced_snapshot() -> String {
    snapshot_text(1, 42).replace("\"forced\":true,", "")
}

#[tokio::test]
async fn should_refuse_the_session_and_send_no_rows_when_the_stream_lacks_forced() {
    let (tx, mut rx) = mpsc::channel(4);
    let command = fake_ssh(
        "unforced",
        &format!("echo '{}'\nexec sleep 30", unforced_snapshot()),
    );
    let ended = tokio::time::timeout(
        Duration::from_secs(10),
        remote::session_report("alpha", command, &tx),
    )
    .await
    .unwrap();
    assert!(matches!(ended.ending, remote::Ending::Unrestricted));
    assert_eq!(ended.accepted(), 0);
    assert!(rx.try_recv().is_err());
    let reason = remote::down_reason("alpha", &ended.ending, ended.status, &ended.stderr);
    assert_eq!(
        reason,
        "alpha logged in without the restricted key: its authorized_keys line lacks command=, or ~/.ssh/config offers another IdentityFile"
    );
}

#[tokio::test]
async fn should_accept_the_session_when_the_stream_says_forced() {
    let (tx, mut rx) = mpsc::channel(4);
    let command = fake_ssh("forced", &format!("echo '{}'", snapshot_text(1, 42)));
    let ended = remote::session_report("alpha", command, &tx).await;
    assert!(matches!(ended.ending, remote::Ending::Eof { accepted: 1 }));
    assert!(rx.try_recv().is_ok());
}
