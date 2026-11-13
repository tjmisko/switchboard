mod common;

use switchboard::{config, names};
use std::fs;

#[test]
fn should_derive_every_config_path_from_one_directory_when_no_override_is_set() {
    let dir = common::scratch(format!("switchboard-config-env-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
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

    unsafe { std::env::set_var("SWITCHBOARD_DASHBOARD_SETTINGS", dir.join("missing.json")) };
    assert_eq!(config::dashboard_settings().unwrap()["away_after_ms"], 300000);
    assert!(!base.exists());
    unsafe { std::env::remove_var("SWITCHBOARD_DASHBOARD_SETTINGS") };

    fs::create_dir_all(config::legacy_config_dir()).unwrap();
    fs::write(
        config::legacy_config_dir().join("dashboard.json"),
        r#"{"away_after_ms": 1234}"#,
    )
    .unwrap();
    config::dashboard_settings().unwrap();
    assert!(!base.exists());
    config::adopt_legacy();
    let adopted = config::dashboard_settings().unwrap();
    assert_eq!(adopted["away_after_ms"], 1234);
    assert!(base.join("dashboard.json").is_file());
}
