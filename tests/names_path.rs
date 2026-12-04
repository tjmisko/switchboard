mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!(
        "switchboard-names-path-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn names_path(cfg: &Path, projects: Option<&Path>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_switchboard"));
    cmd.args(["names", "path"])
        .env("HOME", cfg)
        .env("XDG_CONFIG_HOME", cfg)
        .env_remove("SWITCHBOARD_PROJECTS");
    if let Some(projects) = projects {
        cmd.env("SWITCHBOARD_PROJECTS", projects);
    }
    cmd.output().unwrap()
}

#[test]
fn should_create_nothing_when_neither_file_exists() {
    let cfg = temp("neither");
    let out = names_path(&cfg, None);
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        cfg.join("switchboard/projects.json").to_str().unwrap()
    );
    assert!(!cfg.join("switchboard").exists());
}

#[test]
fn should_print_the_override_and_create_nothing_when_switchboard_projects_is_set() {
    let cfg = temp("override");
    let custom = cfg.join("custom.json");
    let out = names_path(&cfg, Some(&custom));
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        custom.to_str().unwrap()
    );
    assert!(!cfg.join("switchboard").exists());
}

#[test]
fn should_label_sessions_from_a_bare_name_rule_when_the_projects_file_has_one() {
    let cfg = temp("bare");
    fs::create_dir_all(cfg.join("switchboard")).unwrap();
    fs::write(
        cfg.join("switchboard/projects.json"),
        r#"{"projects":{"raw":{"canonical":"bare-canon"}}}"#,
    )
    .unwrap();
    let runtime = cfg.join("run");
    fs::create_dir_all(&runtime).unwrap();
    fs::write(
        runtime.join("live.json"),
        r#"{"targets":[{"boot":"00000000000000000000000000000001","pid":42,"starttime":100,
        "title":"t","project":"raw","agent":"claude","cwd":"/tmp/elsewhere","status":1,
        "focused":false,"tty":1,"observed_at":0,"children":0}]}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .arg("pick")
        .env("HOME", &cfg)
        .env("XDG_CONFIG_HOME", &cfg)
        .env("SWITCHBOARD_RUNTIME_DIR", &runtime)
        .env_remove("SWITCHBOARD_PROJECTS")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("bare-canon"));
}

#[test]
fn should_create_nothing_when_the_library_resolves_names() {
    let cfg = temp("library");
    // SAFETY: the other tests here reach the environment only through std, which locks it against set_var.
    unsafe {
        std::env::set_var("HOME", &cfg);
        std::env::set_var("XDG_CONFIG_HOME", &cfg);
        std::env::remove_var("SWITCHBOARD_PROJECTS");
    }
    let _ = switchboard::names::path();
    let _ = switchboard::names::lookup(Path::new("/tmp/elsewhere"));
    assert!(!cfg.join("switchboard").exists());
}
