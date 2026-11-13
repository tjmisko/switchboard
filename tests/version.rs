mod common;

use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn empty_runtime(name: &str) -> std::path::PathBuf {
    let dir = common::scratch(format!("switchboard-version-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn shape(bin: &str, text: &str) -> bool {
    let Some(version) = text.strip_prefix(&format!("{bin} ")) else {
        return false;
    };
    let Some(version) = version.strip_suffix('\n') else {
        return false;
    };
    let Some((core, rev)) = version.split_once('+') else {
        return false;
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
        && !rev.is_empty()
        && rev
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

#[test]
fn should_print_switchboard_version_and_exit_0_when_switchboard_gets_version() {
    let dir = empty_runtime("a");
    let out = Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .arg("--version")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(shape("switchboard", &String::from_utf8(out.stdout).unwrap()));
    assert!(out.stderr.is_empty());
}

#[test]
fn should_print_hook_version_and_exit_0_when_switchboard_hook_gets_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_switchboard-hook"))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(shape("switchboard-hook", &String::from_utf8(out.stdout).unwrap()));
}

#[test]
fn should_exit_without_waiting_on_stdin_when_switchboard_hook_gets_version() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_switchboard-hook"))
        .arg("--version")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let held = child.stdin.take().unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            drop(held);
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("switchboard-hook --version waited on stdin");
}

#[test]
fn should_start_with_the_cargo_package_version_when_printing_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_switchboard-hook"))
        .arg("--version")
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with(&format!("switchboard-hook {}+", env!("CARGO_PKG_VERSION"))));
    assert!(switchboard::VERSION.starts_with(&format!("{}+", env!("CARGO_PKG_VERSION"))));
}

#[test]
fn should_not_print_a_version_when_versions_is_the_first_argument() {
    let dir = empty_runtime("b");
    let out = Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .arg("--versions")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .env_remove("SWITCHBOARD_RUNTIME_DIR")
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).starts_with("switchboard "));
}

#[test]
fn should_create_no_config_when_switchboard_gets_version_with_a_legacy_file_present() {
    let dir = empty_runtime("c");
    std::fs::create_dir_all(dir.join("switchboard")).unwrap();
    std::fs::write(dir.join("switchboard/projects.json"), "{}").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .arg("--version")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("HOME", &dir)
        .env("XDG_CONFIG_HOME", &dir)
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!dir.join("switchboard").exists());
}

#[test]
fn should_not_print_a_version_when_switchboard_hook_gets_version_after_the_provider() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_switchboard-hook"))
        .args(["x", "--version"])
        .env(
            "SWITCHBOARD_RUNTIME_DIR",
            format!("/tmp/switchboard-missing-{}", std::process::id()),
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().flush().unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(!String::from_utf8_lossy(&out.stdout).starts_with("switchboard-hook "));
}
