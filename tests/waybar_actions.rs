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
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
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
fn should_write_the_rename_into_the_switchboard_file_when_only_the_legacy_file_exists() {
    let dir = temp("legacy");
    fake_rofi(&dir, "echo renamed");
    fs::create_dir_all(dir.join("switchboard")).unwrap();
    let legacy = r#"{"projects": {"/other": {"canonical": "o"}}}"#;
    fs::write(dir.join("switchboard/projects.json"), legacy).unwrap();
    let out = rename(&dir, Some(env!("CARGO_BIN_EXE_switchboard")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let data: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("switchboard/projects.json")).unwrap()).unwrap();
    assert_eq!(data["projects"]["/other"]["canonical"], "o");
    assert_eq!(data["projects"]["/tmp/proj"]["canonical"], "renamed");
    assert_eq!(fs::read_to_string(dir.join("switchboard/projects.json")).unwrap(), legacy);
}

#[test]
fn should_create_the_switchboard_file_when_neither_file_exists() {
    let dir = temp("neither");
    fake_rofi(&dir, "echo renamed");
    let out = rename(&dir, Some(env!("CARGO_BIN_EXE_switchboard")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let data: serde_json::Value =
        serde_json::from_slice(&fs::read(dir.join("switchboard/projects.json")).unwrap()).unwrap();
    assert_eq!(data, serde_json::json!({"projects": {"/tmp/proj": {"canonical": "renamed"}}}));
}

#[test]
fn should_exit_nonzero_without_writing_when_the_resolver_fails() {
    let dir = temp("resolver");
    fake_rofi(&dir, "echo renamed");
    let out = rename(&dir, Some("/bin/false"));
    assert!(!out.status.success());
    assert!(!dir.join("switchboard").exists());
    assert!(!dir.join("switchboard").exists());
}

#[test]
fn should_write_nothing_when_rofi_is_cancelled() {
    let dir = temp("cancel");
    fake_rofi(&dir, "exit 1");
    let out = rename(&dir, Some(env!("CARGO_BIN_EXE_switchboard")));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!dir.join("switchboard/projects.json").exists());
}

#[test]
fn should_run_the_installed_switchboard_when_switchboard_bin_is_unset() {
    let dir = temp("installed");
    fake_rofi(&dir, "echo renamed");
    fs::create_dir_all(dir.join(".local/bin")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_switchboard"), dir.join(".local/bin/switchboard")).unwrap();
    let out = rename(&dir, None);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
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
    assert!(!dir.join("switchboard").exists());
}
