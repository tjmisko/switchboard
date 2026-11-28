mod common;

use switchboard::{config, names};
use std::fs;

#[test]
fn should_derive_every_config_path_from_one_directory_when_no_override_is_set() {
    let dir = common::scratch(format!("switchboard-config-env-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    // SAFETY: the only test in this binary, so nothing else reads the environment.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        std::env::set_var("HOME", &dir);
        std::env::remove_var("SWITCHBOARD_PROJECTS");
        std::env::remove_var("SWITCHBOARD_HOSTS");
        std::env::remove_var("SWITCHBOARD_DASHBOARD_SETTINGS");
    }
    let base = config::config_dir();
    assert_eq!(base, dir.join(config::NAME));
    assert_eq!(names::path().parent().unwrap(), base);
    assert_eq!(config::hosts_path().parent().unwrap(), base);

    // SAFETY: the only test in this binary, so nothing else reads the environment.
    unsafe { std::env::set_var("SWITCHBOARD_DASHBOARD_SETTINGS", dir.join("missing.json")) };
    let defaults = config::dashboard_settings().unwrap();
    assert_eq!(defaults["away_after_ms"], 120000);
    assert_eq!(defaults["switch_engage_ms"], 2000);
    assert_eq!(defaults["excursion_limit_ms"], 600000);
    assert!(!base.exists());
    // SAFETY: the only test in this binary, so nothing else reads the environment.
    unsafe { std::env::remove_var("SWITCHBOARD_DASHBOARD_SETTINGS") };
}
