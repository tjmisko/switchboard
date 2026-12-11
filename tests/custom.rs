// Helpers for the Linux-only renamed-process tests are unused elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
use switchboard::{
    Harness,
    harness::{Custom, Source, parse_customs, read_customs},
};

fn parse(text: &str) -> (Vec<Custom>, Vec<usize>) {
    let (customs, skipped) = parse_customs(text);
    (customs, skipped.into_iter().map(|(line, _)| line).collect())
}

fn temp(name: &str) -> std::path::PathBuf {
    let dir = common::scratch(format!("switchboard-custom-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn should_parse_name_comm_and_words_when_a_line_is_aider_aider_message_m() {
    let (customs, skipped) = parse("aider aider --message -m\n");
    assert!(skipped.is_empty());
    assert_eq!(customs.len(), 1);
    assert_eq!(customs[0].source.as_str(), "aider");
    assert_eq!(customs[0].comm, "aider");
    assert_eq!(customs[0].batch, ["--message", "-m"]);
}

#[test]
fn should_ignore_comments_blank_lines_tabs_and_crlf_when_the_file_mixes_them() {
    let text = "# header\r\n\r\naider\taider  -m # trailing\r\n   \n  # indented\ngoose goose\r\n";
    let (customs, skipped) = parse(text);
    assert!(skipped.is_empty());
    assert_eq!(customs.len(), 2);
    assert_eq!(customs[0].batch, ["-m"]);
    assert_eq!(customs[1].comm, "goose");
}

#[test]
fn should_skip_a_line_when_the_name_is_bad() {
    let long = "a".repeat(33);
    let names = [
        "Aider",
        long.as_str(),
        "a:b",
        "a/b",
        "a\u{1}b",
        "claude",
        "codex",
        "pi",
        "opencode",
        "é",
    ];
    for name in names {
        let (customs, skipped) = parse(&format!("# first\n{name} comm\n"));
        assert!(customs.is_empty(), "{name:?}");
        assert_eq!(skipped, [2], "{name:?}");
    }
}

#[test]
fn should_skip_a_line_when_the_comm_is_missing_too_long_built_in_or_has_a_control_character() {
    let long = "c".repeat(16);
    for line in [
        "aider".to_string(),
        format!("aider {long}"),
        "aider claude".to_string(),
        "aider codex".to_string(),
        "aider pi".to_string(),
        "aider opencode".to_string(),
        "aider a\u{1}b".to_string(),
        "aider a\u{7f}b".to_string(),
    ] {
        let (customs, skipped) = parse(&line);
        assert!(customs.is_empty(), "{line:?}");
        assert_eq!(skipped, [1], "{line:?}");
    }
    let (customs, skipped) = parse(&format!("aider {}", "c".repeat(15)));
    assert_eq!((customs.len(), skipped.len()), (1, 0));
}

#[test]
fn should_keep_the_first_line_when_two_lines_share_a_comm() {
    let (customs, skipped) = parse("aider tool\ngoose tool\n");
    assert_eq!(customs.len(), 1);
    assert_eq!(customs[0].source.as_str(), "aider");
    assert_eq!(skipped, [2]);
}

#[test]
fn should_accept_two_comms_under_one_name() {
    let (customs, skipped) = parse("goose goose run\ngoose goosed\n");
    assert!(skipped.is_empty());
    assert_eq!(customs.len(), 2);
    assert_eq!(customs[0].source, customs[1].source);
}

#[test]
fn should_skip_a_line_when_it_has_17_words_or_a_65_byte_word() {
    let words = vec!["w"; 17].join(" ");
    let long = "w".repeat(65);
    let (customs, skipped) = parse(&format!("a1 c1 {words}\na2 c2 {long}\n"));
    assert!(customs.is_empty());
    assert_eq!(skipped, [1, 2]);
    let ok_words = vec!["w"; 16].join(" ");
    let edge = "w".repeat(64);
    let (customs, skipped) = parse(&format!("a1 c1 {ok_words}\na2 c2 {edge}\n"));
    assert_eq!((customs.len(), skipped.len()), (2, 0));
}

#[test]
fn should_stop_at_32_lines_when_the_file_has_40_valid_lines() {
    let text: String = (0..40).map(|i| format!("tool{i} c{i}\n")).collect();
    let (customs, skipped) = parse(&text);
    assert_eq!(customs.len(), 32);
    assert_eq!(skipped.len(), 8);
    assert_eq!(skipped[0], 33);
}

#[test]
fn should_return_no_harnesses_when_the_file_is_missing() {
    let dir = temp("missing");
    let (customs, skipped) = read_customs(&dir.join("harnesses")).unwrap();
    assert!(customs.is_empty() && skipped.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_error_naming_the_file_when_it_is_not_utf8_or_is_a_directory() {
    let dir = temp("invalid");
    let path = dir.join("harnesses");
    std::fs::write(&path, [0xff, 0xfe, b'\n']).unwrap();
    let error = read_customs(&path).unwrap_err();
    assert!(error.to_string().contains("harnesses"), "{error}");
    assert!(read_customs(&dir).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_not_panic_when_the_file_is_a_megabyte_of_nuls_or_one_huge_line() {
    let nuls = "\0".repeat(1 << 20);
    let (customs, skipped) = parse(&nuls);
    assert!(customs.is_empty());
    assert_eq!(skipped, [1]);
    let huge = format!("aider aider {}", "x ".repeat(1 << 19));
    let (customs, skipped) = parse(&huge);
    assert!(customs.is_empty());
    assert_eq!(skipped, [1]);
    let no_newline = "n".repeat(1 << 20);
    assert!(parse(&no_newline).0.is_empty());
}

#[test]
fn should_resolve_a_configured_comm_to_its_name_and_leave_unknown_comms_unresolved() {
    let (customs, _) = parse_customs("aider aider\n");
    let (harness, custom) = Harness::from_comm("aider", &customs).unwrap();
    assert_eq!(harness.name(), "aider");
    assert!(custom.is_some());
    assert!(Harness::from_comm("vim", &customs).is_none());
    assert!(Harness::from_comm("Aider", &customs).is_none());
    assert!(Harness::from_comm("", &customs).is_none());
    let (harness, custom) = Harness::from_comm("claude", &customs).unwrap();
    assert_eq!(harness, Harness::Claude);
    assert!(custom.is_none());
}

#[test]
fn should_accept_configured_and_built_in_names_and_reject_others() {
    let (customs, _) = parse_customs("aider aider\n");
    assert_eq!(
        Harness::configured("aider", &customs).unwrap().name(),
        "aider"
    );
    assert_eq!(
        Harness::configured("claude", &customs),
        Some(Harness::Claude)
    );
    for name in ["goose", "Aider", "aider:x", "", "ai der"] {
        assert!(Harness::configured(name, &customs).is_none(), "{name:?}");
    }
    assert!(Harness::configured("aider", &[]).is_none());
    assert!(Source::parse("aider").is_some());
}

mod common;
#[cfg(unix)]
use common::{Pty, Tool};

#[cfg(unix)]
fn customs_for(tool: &Tool, words: &str) -> Vec<Custom> {
    let (customs, skipped) = parse_customs(&format!("pbtool {} {words}\n", tool.comm));
    assert!(skipped.is_empty());
    customs
}

#[cfg(unix)]
fn found(customs: &[Custom], pid: i32) -> Option<switchboard::Process> {
    switchboard::process::scan_harnesses(customs)
        .unwrap()
        .into_iter()
        .find(|p| p.pid == pid)
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_adopt_a_custom_process_with_its_name_and_tty_when_it_runs_on_a_pty() {
    let tool = Tool::sleep();
    let customs = customs_for(&tool, "");
    let pty = Pty::spawn(&tool, &["300"], &[]);
    let process = found(&customs, pty.pid).expect("adopted");
    assert_eq!(process.harness.name(), "pbtool");
    assert_ne!(process.tty, 0);
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_not_adopt_a_custom_process_when_it_has_no_controlling_tty() {
    let tool = Tool::sleep();
    let customs = customs_for(&tool, "");
    let mut child = tool.setsid(&["300"]);
    let pid = child.id() as i32;
    let adopted = found(&customs, pid);
    let snap = switchboard::process::key_for_pid(pid)
        .and_then(|k| switchboard::process::snapshot(k, &customs));
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(adopted.is_none());
    assert!(snap.is_none());
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_not_adopt_a_custom_process_when_its_argv_holds_a_listed_word() {
    let tool = Tool::sh();
    let customs = customs_for(&tool, "--message");
    let pty = Pty::spawn(&tool, &["-c", "read x", "--message"], &[]);
    assert!(found(&customs, pty.pid).is_none());
    let plain = customs_for(&tool, "");
    assert!(found(&plain, pty.pid).is_some());
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_not_adopt_anything_new_when_customs_are_empty() {
    let tool = Tool::sleep();
    let pty = Pty::spawn(&tool, &["300"], &[]);
    assert!(found(&[], pty.pid).is_none());
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_snapshot_a_custom_key_on_a_pty_and_refuse_it_without_customs() {
    let tool = Tool::sleep();
    let customs = customs_for(&tool, "");
    let pty = Pty::spawn(&tool, &["300"], &[]);
    let key = switchboard::process::key_for_pid(pty.pid).unwrap();
    let process = switchboard::process::snapshot(key, &customs).unwrap();
    assert_eq!(process.harness.name(), "pbtool");
    assert_ne!(process.tty, 0);
    assert!(switchboard::process::snapshot(key, &[]).is_none());
}

#[cfg(unix)]
fn tty_nr(pid: i32) -> i32 {
    switchboard::sys::stat(pid).unwrap().unwrap().tty
}

#[cfg(unix)]
fn pbtool() -> Source {
    Source::parse("pbtool").unwrap()
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_bind_with_the_real_tty_when_the_datagram_source_is_the_configured_name() {
    let tool = Tool::sleep();
    let customs = customs_for(&tool, "");
    let pty = Pty::spawn(&tool, &["300"], &[]);
    let key = switchboard::process::key_for_pid(pty.pid).unwrap();
    let bound =
        switchboard::process::bind(pbtool(), pty.pid, key.starttime, None, &customs).unwrap();
    assert_ne!(tty_nr(pty.pid), 0);
    assert_eq!(bound.tty, tty_nr(pty.pid));
    assert_eq!(bound.harness.name(), "pbtool");
    assert_eq!(bound.process_key(), key);
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_refuse_to_bind_when_the_comm_is_configured_under_another_name() {
    let tool = Tool::sleep();
    let (customs, _) = parse_customs(&format!("other {}\n", tool.comm));
    let pty = Pty::spawn(&tool, &["300"], &[]);
    let key = switchboard::process::key_for_pid(pty.pid).unwrap();
    assert!(switchboard::process::bind(pbtool(), pty.pid, key.starttime, None, &customs).is_none());
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_bind_with_tty_zero_when_the_comm_is_not_configured() {
    let tool = Tool::sleep();
    let pty = Pty::spawn(&tool, &["300"], &[]);
    let key = switchboard::process::key_for_pid(pty.pid).unwrap();
    for customs in [Vec::new(), parse_customs("other somethingelse\n").0] {
        let bound =
            switchboard::process::bind(pbtool(), pty.pid, key.starttime, None, &customs).unwrap();
        assert_eq!(bound.tty, 0);
    }
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_bind_with_tty_zero_when_the_configured_process_has_no_controlling_tty() {
    let tool = Tool::sleep();
    let customs = customs_for(&tool, "");
    let mut child = tool.setsid(&["300"]);
    let pid = child.id() as i32;
    let key = switchboard::process::key_for_pid(pid).unwrap();
    let bound = switchboard::process::bind(pbtool(), pid, key.starttime, None, &customs);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(bound.unwrap().tty, 0);
}

#[cfg(unix)]
#[test]
fn should_return_no_harnesses_when_the_path_is_a_fifo() {
    let dir = temp("fifo");
    let path = dir.join("harnesses");
    let status = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success());
    let (tx, rx) = std::sync::mpsc::channel();
    let probe = path.clone();
    std::thread::spawn(move || {
        let _ = tx.send(read_customs(&probe));
    });
    let result = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("read_customs blocked on a fifo");
    if let Ok((customs, _)) = result {
        assert!(customs.is_empty());
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_refuse_the_file_when_it_is_over_the_size_cap() {
    let dir = temp("oversized");
    let path = dir.join("harnesses");
    let mut text = String::from("aider aider\n");
    text.push_str(&"# pad\n".repeat(4000));
    std::fs::write(&path, text).unwrap();
    let (customs, skipped) = read_customs(&path).unwrap();
    assert!(customs.is_empty());
    assert_eq!(skipped.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_refuse_the_path_when_it_is_a_directory() {
    let dir = temp("directory");
    assert!(read_customs(&dir).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_yield_no_harnesses_when_the_comm_is_a_shell() {
    for shell in ["sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh"] {
        let (customs, skipped) = parse(&format!("x {shell}\n"));
        assert!(customs.is_empty(), "{shell}");
        assert_eq!(skipped, vec![1], "{shell}");
    }
}
