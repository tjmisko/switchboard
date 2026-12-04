mod common;

use serde_json::json;
use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use switchboard::{
    federation::{RemoteKey, RemoteRow},
    process::ProcessKey,
    reattach::{self, TmuxPane, Unbound},
};

const BOOT: &str = "0123456789abcdef0123456789abcdef";

fn key() -> RemoteKey {
    RemoteKey {
        host: "macbook".into(),
        boot: BOOT.into(),
        pid: 42,
        starttime: 7,
    }
}

fn row(stale: bool, reattach: Option<bool>) -> RemoteRow {
    let mut json = json!({"host": "macbook"});
    if let Some(reattach) = reattach {
        json["reattach"] = reattach.into();
    }
    RemoteRow {
        key: key(),
        status: 0,
        suspended: false,
        stale,
        pane: None,
        place: None,
        observed_at: 0,
        json,
    }
}

fn environ(entries: &[&str]) -> Vec<u8> {
    entries.iter().flat_map(|e| e.bytes().chain([0])).collect()
}

#[test]
fn should_read_the_socket_server_and_pane_when_the_environment_is_inside_tmux() {
    let env = environ(&[
        "HOME=/x",
        "TMUX=/private/tmp/tmux-502/default,1234,0",
        "TMUX_PANE=%12",
    ]);
    assert_eq!(
        reattach::tmux_pane(&env),
        Some(TmuxPane {
            socket: "/private/tmp/tmux-502/default".into(),
            server: 1234,
            pane: "%12".into()
        })
    );
}

#[test]
fn should_keep_commas_in_the_socket_path_when_splitting_the_tmux_variable() {
    let env = environ(&["TMUX=/tmp/a,b/default,99,3", "TMUX_PANE=%0"]);
    assert_eq!(
        reattach::tmux_pane(&env).unwrap().socket,
        "/tmp/a,b/default"
    );
}

#[test]
fn should_find_no_pane_when_the_tmux_variables_are_missing_or_malformed() {
    let cases: &[&[&str]] = &[
        &[],
        &["TMUX_PANE=%1"],
        &["TMUX=/tmp/t,1,0"],
        &["TMUX=", "TMUX_PANE=%1"],
        &["TMUX=/tmp/t,1,0", "TMUX_PANE="],
        &["TMUX=/tmp/t,1,0", "TMUX_PANE=%"],
        &["TMUX=/tmp/t,1,0", "TMUX_PANE=1"],
        &["TMUX=/tmp/t,1,0", "TMUX_PANE=%1a"],
        &["TMUX=/tmp/t,1,0", "TMUX_PANE=%1;kill-server"],
        &["TMUX=relative/sock,1,0", "TMUX_PANE=%1"],
        &["TMUX=/tmp/t,0,0", "TMUX_PANE=%1"],
        &["TMUX=/tmp/t,-4,0", "TMUX_PANE=%1"],
        &["TMUX=/tmp/t,x,0", "TMUX_PANE=%1"],
        &["TMUX=/tmp/t", "TMUX_PANE=%1"],
        &["TMUX=/tmp/t\x1b[2J,1,0", "TMUX_PANE=%1"],
        &["XTMUX=/tmp/t,1,0", "TMUX_PANE=%1"],
        &["TMUXX=/tmp/t,1,0", "TMUX_PANE=%1"],
    ];
    for case in cases {
        assert_eq!(reattach::tmux_pane(&environ(case)), None, "{case:?}");
    }
}

#[test]
fn should_find_no_pane_when_the_environment_is_not_utf8_or_unterminated() {
    assert_eq!(
        reattach::tmux_pane(b"TMUX=/tmp/\xff,1,0\0TMUX_PANE=%1\0"),
        None
    );
    assert!(reattach::tmux_pane(b"TMUX=/tmp/t,1,0\0TMUX_PANE=%1").is_some());
}

#[test]
fn should_select_the_pane_before_attaching_when_building_tmux_arguments() {
    let pane = TmuxPane {
        socket: "/tmp/s".into(),
        server: 1,
        pane: "%3".into(),
    };
    assert_eq!(
        reattach::tmux_args(&pane),
        [
            "-S",
            "/tmp/s",
            "select-window",
            "-t",
            "%3",
            ";",
            "select-pane",
            "-t",
            "%3",
            ";",
            "attach-session",
            "-t",
            "%3"
        ]
    );
}

#[test]
fn should_parse_the_process_key_when_the_tail_is_well_formed() {
    let key = reattach::parse_tail(&format!("boot:{BOOT}:pid:42:start:7")).unwrap();
    assert_eq!(
        key,
        ProcessKey {
            pid: 42,
            starttime: 7,
            boot: 0x0123456789abcdef0123456789abcdef
        }
    );
    let upper =
        reattach::parse_tail(&format!("boot:{}:pid:42:start:7", BOOT.to_uppercase())).unwrap();
    assert_eq!(upper, key);
}

#[test]
fn should_refuse_the_tail_when_it_is_malformed() {
    for tail in [
        String::new(),
        "boot:x:pid:1:start:1".into(),
        format!("boot:{BOOT}:pid:0:start:1"),
        format!("boot:{BOOT}:pid:-1:start:1"),
        format!("boot:{BOOT}:pid:4294967296:start:1"),
        format!("boot:{BOOT}:pid:1:start:"),
        format!("boot:{BOOT}:pid:1:start:1:extra"),
        format!("host:macbook:boot:{BOOT}:pid:1:start:1"),
        format!("boot:{BOOT}:pid:1;rm:start:1"),
    ] {
        assert_eq!(reattach::parse_tail(&tail), None, "{tail}");
    }
}

#[test]
fn should_put_the_host_after_the_option_terminator_when_building_ssh_arguments() {
    assert_eq!(
        reattach::ssh_args(&key()),
        [
            "-t",
            "--",
            "macbook",
            "~/.local/bin/switchboard",
            "attach",
            &format!("boot:{BOOT}:pid:42:start:7")
        ]
    );
}

#[test]
fn should_name_the_alias_and_session_when_building_the_bind_value() {
    assert_eq!(
        reattach::bind_value(&key()),
        format!("macbook:boot:{BOOT}:pid:42:start:7")
    );
}

#[test]
fn should_append_the_attach_command_when_building_the_terminal_command() {
    let terminal: Vec<String> = ["wezterm", "cli", "spawn", "--new-window", "--"]
        .map(String::from)
        .to_vec();
    let (program, args) = reattach::spawn_args(&terminal, Path::new("/bin/sb"), &key()).unwrap();
    assert_eq!(program, "wezterm");
    assert_eq!(
        args,
        [
            "cli",
            "spawn",
            "--new-window",
            "--",
            "/bin/sb",
            "attach",
            &key().selector()
        ]
    );
}

#[test]
fn should_run_the_program_alone_when_the_terminal_has_no_arguments() {
    let (program, args) =
        reattach::spawn_args(&["foot".into()], Path::new("/bin/sb"), &key()).unwrap();
    assert_eq!(program, "foot");
    assert_eq!(args, ["/bin/sb", "attach", &key().selector()]);
}

#[test]
fn should_build_no_command_when_the_terminal_is_empty() {
    assert_eq!(
        reattach::spawn_args(&[], Path::new("/bin/sb"), &key()),
        None
    );
}

#[test]
fn should_reattach_when_an_unbound_row_is_fresh_and_reattachable() {
    assert_eq!(
        reattach::unbound(Some(&row(false, Some(true)))),
        Unbound::Reattach
    );
}

#[test]
fn should_refuse_when_an_unbound_row_is_not_in_tmux() {
    let reason = Unbound::Refuse("remote session is not bound to a local pane");
    assert_eq!(reattach::unbound(Some(&row(false, Some(false)))), reason);
    assert_eq!(reattach::unbound(Some(&row(false, None))), reason);
}

#[test]
fn should_refuse_without_opening_a_window_when_the_host_is_stale() {
    assert_eq!(
        reattach::unbound(Some(&row(true, Some(true)))),
        Unbound::Refuse("remote host is unreachable")
    );
}

#[test]
fn should_refuse_when_the_row_is_gone() {
    assert_eq!(
        reattach::unbound(None),
        Unbound::Refuse("unknown remote session")
    );
}

#[tokio::test]
async fn should_report_an_error_when_the_terminal_program_is_missing() {
    let error = reattach::spawn(vec!["/nonexistent/terminal".into()], key())
        .await
        .unwrap_err();
    assert!(
        error.to_string().starts_with("/nonexistent/terminal:"),
        "{error}"
    );
}

#[tokio::test]
async fn should_report_an_error_when_the_terminal_exits_with_failure() {
    let error = reattach::spawn(vec!["false".into()], key())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("exited with"), "{error}");
}

#[tokio::test]
async fn should_succeed_when_the_terminal_keeps_running() {
    let started = Instant::now();
    assert!(
        reattach::spawn(
            ["sh", "-c", "sleep 5", "sh"].map(String::from).to_vec(),
            key()
        )
        .await
        .is_ok()
    );
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn should_refuse_with_session_ended_when_the_process_is_gone() {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    let tail = format!(
        "boot:{:032x}:pid:{pid}:start:1",
        switchboard::process::boot_id()
    );
    let error = reattach::cli(&tail).unwrap_err().to_string();
    assert!(error.ends_with(": session ended"), "{error}");
}

#[test]
fn should_refuse_a_malformed_selector_when_attaching_from_the_local_side() {
    let error = reattach::cli("host:macbook:boot:x")
        .unwrap_err()
        .to_string();
    assert_eq!(error, "attach: malformed selector");
}

struct Tmux {
    socket: PathBuf,
}

impl Tmux {
    fn start(name: &str) -> Option<Tmux> {
        if Command::new("tmux").arg("-V").output().is_err() {
            eprintln!("skipping: tmux is not installed");
            return None;
        }
        let socket = common::scratch(format!("switchboard-tmux-{name}-{}", std::process::id()));
        let tmux = Tmux { socket };
        assert!(
            tmux.run(&[
                "new-session",
                "-d",
                "-s",
                "agent",
                "-x",
                "80",
                "-y",
                "24",
                "sleep 60"
            ])
            .status
            .success()
        );
        Some(tmux)
    }

    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new("tmux")
            .arg("-S")
            .arg(&self.socket)
            .args(args)
            .env_remove("TMUX")
            .output()
            .unwrap()
    }

    fn text(&self, args: &[&str]) -> String {
        String::from_utf8(self.run(args).stdout)
            .unwrap()
            .trim()
            .to_owned()
    }

    fn pane_process(&self) -> ProcessKey {
        let pid: i32 = self
            .text(&["display", "-p", "-t", "agent", "#{pane_pid}"])
            .parse()
            .unwrap();
        let started = Instant::now();
        while switchboard::sys::cmdline(pid)
            .and_then(|argv| argv.into_iter().next())
            .is_none_or(|arg| arg.contains("tmux"))
        {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "pane process never ran its command"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        switchboard::process::key_for_pid(pid).unwrap()
    }
}

impl Drop for Tmux {
    fn drop(&mut self) {
        let _ = self.run(&["kill-server"]);
    }
}

fn tail(key: ProcessKey) -> String {
    format!(
        "boot:{:032x}:pid:{}:start:{}",
        key.boot, key.pid, key.starttime
    )
}

const PTY: &str = "import os,pty,sys\npid,fd=pty.fork()\nif pid==0:\n    os.execv(sys.argv[1],sys.argv[1:])\nprint(pid,flush=True)\nwhile True:\n    try:\n        if not os.read(fd,4096): break\n    except OSError: break\nos.waitpid(pid,0)\n";

fn attach_in_pty(tail: &str) -> Child {
    let mut child = Command::new("python3")
        .args([
            "-I",
            "-c",
            PTY,
            env!("CARGO_BIN_EXE_switchboard"),
            "attach",
            tail,
        ])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("TERM", "xterm-256color")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    child
}

#[test]
fn should_report_reattachable_when_the_process_runs_inside_tmux() {
    let Some(tmux) = Tmux::start("inside") else {
        return;
    };
    assert!(reattach::reattachable(tmux.pane_process()));
}

#[test]
fn should_not_report_reattachable_when_the_process_runs_outside_tmux() {
    let mut child = Command::new("sleep")
        .arg("30")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .spawn()
        .unwrap();
    let key = switchboard::process::key_for_pid(child.id() as i32).unwrap();
    assert!(!reattach::reattachable(key));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn should_not_report_reattachable_when_the_starttime_is_stale() {
    let Some(tmux) = Tmux::start("stale") else {
        return;
    };
    let key = tmux.pane_process();
    assert!(!reattach::reattachable(ProcessKey {
        starttime: key.starttime + 1,
        ..key
    }));
}

#[test]
fn should_attach_a_tmux_client_to_the_agent_pane_when_attaching_on_the_host() {
    let Some(tmux) = Tmux::start("attach") else {
        return;
    };
    assert!(
        tmux.run(&["new-window", "-d", "-t", "agent", "sleep 60"])
            .status
            .success()
    );
    let key = tmux.pane_process();
    let pane = tmux.text(&["display", "-p", "-t", "agent:0", "#{pane_id}"]);
    tmux.run(&["select-window", "-t", "agent:1"]);
    let mut client = attach_in_pty(&tail(key));
    let started = Instant::now();
    while tmux.text(&["list-clients", "-F", "#{session_name}"]) != "agent" {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "no client attached"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        tmux.text(&["display", "-p", "-t", "agent", "#{pane_id}"]),
        pane
    );
    let _ = client.kill();
    let _ = client.wait();
}

#[test]
fn should_let_a_second_client_join_when_one_is_already_attached() {
    let Some(tmux) = Tmux::start("join") else {
        return;
    };
    let key = tmux.pane_process();
    let mut first = attach_in_pty(&tail(key));
    let mut second = attach_in_pty(&tail(key));
    let started = Instant::now();
    while tmux
        .text(&["list-clients", "-F", "#{session_name}"])
        .lines()
        .count()
        != 2
    {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "both clients should stay attached"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    for child in [&mut first, &mut second] {
        let _ = child.kill();
        let _ = child.wait();
    }
}
