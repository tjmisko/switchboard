use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-names-path-{}-{name}", std::process::id()));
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
fn should_print_the_override_and_not_migrate_when_switchboard_projects_is_set() {
    let cfg = temp("override");
    fs::create_dir_all(cfg.join("switchboard")).unwrap();
    fs::write(cfg.join("switchboard/projects.json"), "{}").unwrap();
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
fn should_print_the_switchboard_path_and_copy_the_legacy_file_when_only_the_legacy_file_exists() {
    let cfg = temp("legacy");
    fs::create_dir_all(cfg.join("switchboard")).unwrap();
    let legacy = cfg.join("switchboard/projects.json");
    fs::write(&legacy, r#"{"projects": {"/x": {"canonical": "ex"}}}"#).unwrap();
    let out = names_path(&cfg, None);
    assert!(out.status.success());
    let new = cfg.join("switchboard/projects.json");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), new.to_str().unwrap());
    assert_eq!(fs::read(&new).unwrap(), fs::read(&legacy).unwrap());
}

#[test]
fn should_keep_the_switchboard_file_when_both_exist() {
    let cfg = temp("both");
    fs::create_dir_all(cfg.join("switchboard")).unwrap();
    fs::create_dir_all(cfg.join("switchboard")).unwrap();
    fs::write(cfg.join("switchboard/projects.json"), "{\"old\":1}").unwrap();
    fs::write(cfg.join("switchboard/projects.json"), "{\"new\":1}").unwrap();
    names_path(&cfg, None);
    assert_eq!(fs::read(cfg.join("switchboard/projects.json")).unwrap(), b"{\"new\":1}");
}
