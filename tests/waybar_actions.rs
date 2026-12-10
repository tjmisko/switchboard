#![cfg(unix)]
mod common;

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-actions-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("run")).unwrap();
    fs::create_dir_all(dir.join("bin")).unwrap();
    fs::write(
        dir.join("run/live.json"),
        r#"{"targets":[{"boot":"b","pid":1,"starttime":1,"project":"raw","cwd":"/tmp/proj/.worktrees/x"}]}"#,
    )
    .unwrap();
    dir
}

fn fake_rofi(dir: &Path, script: &str) {
    let path = dir.join("bin/rofi");
    fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn rename(dir: &Path, bin: Option<&str>) -> Output {
    let path = format!(
        "{}:{}",
        dir.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let mut command = Command::new("python3");
    match bin {
        Some(bin) => command.env("SWITCHBOARD_BIN", bin),
        None => command.env_remove("SWITCHBOARD_BIN"),
    };
    command
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/waybar-actions.py"))
        .args(["rename", "0"])
        .env("SWITCHBOARD_RUNTIME_DIR", dir.join("run"))
        .env("XDG_CONFIG_HOME", dir)
        .env("HOME", dir)
        .env("PATH", path)
        .env_remove("SWITCHBOARD_PROJECTS")
        .output()
        .unwrap()
}

#[test]
fn should_create_the_switchboard_file_when_neither_file_exists() {
    let dir = temp("neither");
    fake_rofi(&dir, "echo renamed");
    let out = rename(&dir, Some(env!("CARGO_BIN_EXE_switchboard")));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let data: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("switchboard/projects.json")).unwrap()).unwrap();
    assert_eq!(
        data,
        serde_json::json!({"projects": {"/tmp/proj": {"canonical": "renamed"}}})
    );
}

#[test]
fn should_exit_nonzero_without_writing_when_the_resolver_fails() {
    let dir = temp("resolver");
    fake_rofi(&dir, "echo renamed");
    let out = rename(&dir, Some("/bin/false"));
    assert!(!out.status.success());
    assert!(!dir.join("switchboard").exists());
}

#[test]
fn should_write_nothing_when_rofi_is_cancelled() {
    let dir = temp("cancel");
    fake_rofi(&dir, "exit 1");
    let out = rename(&dir, Some(env!("CARGO_BIN_EXE_switchboard")));
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!dir.join("switchboard/projects.json").exists());
}

#[test]
fn should_run_the_installed_switchboard_when_switchboard_bin_is_unset() {
    let dir = temp("installed");
    fake_rofi(&dir, "echo renamed");
    fs::create_dir_all(dir.join(".local/bin")).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_switchboard"),
        dir.join(".local/bin/switchboard"),
    )
    .unwrap();
    let out = rename(&dir, None);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let data: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("switchboard/projects.json")).unwrap()).unwrap();
    assert_eq!(data["projects"]["/tmp/proj"]["canonical"], "renamed");
}

#[test]
fn should_exit_nonzero_without_writing_when_switchboard_bin_is_unset_and_nothing_is_installed() {
    let dir = temp("uninstalled");
    fake_rofi(&dir, "echo renamed");
    let out = rename(&dir, None);
    assert!(!out.status.success());
    assert!(!dir.join("switchboard").exists());
}

fn picker_dir(name: &str, live: &str, choice: Option<&str>) -> PathBuf {
    let dir = temp(name);
    fs::write(dir.join("run/live.json"), live).unwrap();
    let menu = dir.join("menu");
    let pick = choice
        .map(|c| format!("echo {c}"))
        .unwrap_or("exit 1".into());
    fake_rofi(&dir, &format!("cat > {}\n{pick}", menu.display()));
    let record = dir.join("bin/record");
    let real = env!("CARGO_BIN_EXE_switchboard");
    let ran = dir.join("ran");
    fs::write(
        &record,
        format!(
            "#!/bin/sh\n[ \"$1\" = bar ] && exec {real} \"$@\"\necho \"$@\" > {}\n",
            ran.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&record, fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

fn picker(dir: &Path) -> (Vec<String>, Option<String>) {
    let path = format!(
        "{}:{}",
        dir.join("bin").display(),
        std::env::var("PATH").unwrap()
    );
    let out = Command::new("python3")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/waybar-actions.py"))
        .arg("picker")
        .env("SWITCHBOARD_BIN", dir.join("bin/record"))
        .env("SWITCHBOARD_RUNTIME_DIR", dir.join("run"))
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("PATH", path)
        .env_remove("SWITCHBOARD_PROJECTS")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let menu = fs::read_to_string(dir.join("menu")).unwrap_or_default();
    let ran = fs::read_to_string(dir.join("ran"))
        .ok()
        .map(|text| text.trim().to_owned());
    (menu.lines().map(String::from).collect(), ran)
}

const TWO_AGENTS: &str = r#"{"targets":[
  {"boot":"b","pid":1,"starttime":10,"selector":"boot:b:pid:1:start:10","project":"alpha","cwd":"/tmp/a","focused":true,
   "readers":[{"pid":501,"name":"limpid","since":0,"focused":false},{"pid":502,"name":"limpid","since":0,"focused":true}]},
  {"boot":"b","pid":2,"starttime":20,"selector":"boot:b:pid:2:start:20","project":"beta","cwd":"/tmp/b","readers":[]}],
 "unattached_readers":[{"pid":900,"name":"limpid","since":0,"focused":false}]}"#;

#[test]
fn should_indent_reader_rows_under_their_agent_row_when_the_target_has_readers() {
    let dir = picker_dir("picker-nest", TWO_AGENTS, None);
    let (lines, _) = picker(&dir);
    assert_eq!(lines.len(), 5, "{lines:?}");
    assert!(
        lines[0].contains("alpha") && !lines[0].contains('\u{21b3}'),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("\u{21b3}")
            && lines[1].contains("limpid")
            && lines[1].contains("pid 501"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].contains("\u{21b3}") && lines[2].contains("pid 502"),
        "{}",
        lines[2]
    );
    assert!(lines[3].contains("beta"), "{}", lines[3]);
}

#[test]
fn should_mark_the_focused_reader_row_when_the_reader_is_focused() {
    let dir = picker_dir("picker-focus", TWO_AGENTS, None);
    let (lines, _) = picker(&dir);
    assert!(
        lines[1].starts_with("<span foreground=\"#2a2a3d\">.</span>"),
        "{}",
        lines[1]
    );
    assert!(
        lines[2].starts_with("<span foreground=\"#fab387\">*</span>"),
        "{}",
        lines[2]
    );
}

#[test]
fn should_list_unattached_readers_last_when_there_are_attached_ones() {
    let dir = picker_dir("picker-last", TWO_AGENTS, None);
    let (lines, _) = picker(&dir);
    let last = lines.last().unwrap();
    assert!(
        last.contains("pid 900") && !last.contains('\u{21b3}'),
        "{last}"
    );
}

#[test]
fn should_show_the_picker_when_only_unattached_readers_exist() {
    let live = r#"{"targets":[],"unattached_readers":[{"pid":900,"name":"limpid","since":0,"focused":false}]}"#;
    let dir = picker_dir("picker-only", live, None);
    let (lines, _) = picker(&dir);
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains("pid 900"));
}

#[test]
fn should_list_agent_rows_unchanged_when_live_json_has_no_reader_fields() {
    let live = r#"{"targets":[{"boot":"b","pid":1,"starttime":10,"selector":"boot:b:pid:1:start:10","project":"alpha","cwd":"/tmp/a"}]}"#;
    let dir = picker_dir("picker-old", live, Some("0"));
    let (lines, ran) = picker(&dir);
    assert_eq!(lines.len(), 1);
    assert_eq!(ran.as_deref(), Some("focus boot:b:pid:1:start:10"));
}

#[test]
fn should_show_the_board_label_when_display_json_is_absent() {
    let key = switchboard::process::key_for_pid(std::process::id() as i32).unwrap();
    let live = serde_json::json!({"version": 1, "publisher_pid": key.pid, "publisher_started": key.starttime,
        "publisher_boot": format!("{:032x}", key.boot), "targets": [{"boot": "b", "pid": 1, "starttime": 10,
        "selector": "boot:b:pid:1:start:10", "project": "alpha", "title": "Fix the bug", "agent": "claude",
        "cwd": "/tmp/a", "status": 1}]});
    let dir = picker_dir("picker-board", &live.to_string(), Some("0"));
    let (lines, ran) = picker(&dir);
    assert!(!dir.join("run/display.json").exists());
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("alpha Fix The Bug"), "{}", lines[0]);
    assert_eq!(ran.as_deref(), Some("focus boot:b:pid:1:start:10"));
}

#[test]
fn should_run_focus_reader_with_the_pid_when_a_reader_row_is_chosen() {
    let dir = picker_dir("picker-choose", TWO_AGENTS, Some("2"));
    let (_, ran) = picker(&dir);
    assert_eq!(ran.as_deref(), Some("focus-reader 502"));
}

#[test]
fn should_run_focus_reader_when_an_unattached_reader_is_chosen() {
    let dir = picker_dir("picker-loose", TWO_AGENTS, Some("4"));
    let (_, ran) = picker(&dir);
    assert_eq!(ran.as_deref(), Some("focus-reader 900"));
}

#[test]
fn should_run_nothing_when_the_picker_is_cancelled() {
    let dir = picker_dir("picker-cancel", TWO_AGENTS, None);
    let (_, ran) = picker(&dir);
    assert_eq!(ran, None);
}
