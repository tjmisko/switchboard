mod common;

#[cfg(feature = "dashboard")]
use std::net::SocketAddr;
use std::{path::PathBuf, process::Command};
use switchboard::config::{Record, resolve_record, rewrite_record};

#[cfg(feature = "dashboard")]
fn default_address() -> SocketAddr {
    "127.0.0.1:8788".parse().unwrap()
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-record-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn switchboard(config: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .args(args)
        .env("SWITCHBOARD_CONFIG", config)
        .env("HOME", config.parent().unwrap())
        .env("XDG_CONFIG_HOME", config.parent().unwrap())
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .output()
        .unwrap()
}

#[cfg(feature = "dashboard")]
#[test]
fn should_record_history_and_serve_the_dashboard_when_no_config_file_exists() {
    assert_eq!(
        resolve_record(None, None, None).unwrap(),
        Record::Dashboard(default_address())
    );
}

#[cfg(feature = "history")]
#[test]
fn should_record_history_and_open_no_listener_when_the_config_says_history() {
    let file = "record history\nlisten 127.0.0.1:9000\n";
    assert_eq!(
        resolve_record(Some(file), None, None).unwrap(),
        Record::History
    );
}

#[test]
fn should_record_nothing_when_the_config_says_nothing() {
    assert_eq!(
        resolve_record(Some("record nothing\n"), None, None).unwrap(),
        Record::Nothing
    );
}

#[cfg(feature = "dashboard")]
#[test]
fn should_serve_the_listen_address_from_the_file_when_the_record_is_dashboard() {
    let file = "record dashboard  # nothing | history | dashboard\nlisten 127.0.0.1:9000\n";
    assert_eq!(
        resolve_record(Some(file), None, None).unwrap(),
        Record::Dashboard("127.0.0.1:9000".parse().unwrap())
    );
}

#[test]
fn should_reject_a_config_line_whose_record_value_is_not_nothing_history_or_dashboard() {
    let error = resolve_record(Some("# top\nrecord everything\n"), None, None).unwrap_err();
    let message = error.to_string();
    assert!(message.contains("line 2"), "{message}");
    assert!(
        message.contains("nothing, history or dashboard"),
        "{message}"
    );
}

#[test]
fn should_reject_a_config_file_when_it_has_an_unknown_key_or_a_repeated_key() {
    assert!(resolve_record(Some("verbose yes\n"), None, None).is_err());
    assert!(resolve_record(Some("record history\nrecord nothing\n"), None, None).is_err());
}

#[test]
fn should_reject_a_listen_address_when_it_is_not_loopback() {
    assert!(resolve_record(Some("listen 0.0.0.0:8788\n"), None, None).is_err());
    assert!(resolve_record(Some("listen nowhere\n"), None, None).is_err());
}

#[cfg(feature = "dashboard")]
#[test]
fn should_let_an_environment_variable_override_the_config_file() {
    let file = "record nothing\nlisten 127.0.0.1:9000\n";
    assert_eq!(
        resolve_record(Some(file), Some("history"), None).unwrap(),
        Record::History
    );
    assert_eq!(
        resolve_record(
            Some("record dashboard\nlisten 127.0.0.1:9000\n"),
            None,
            Some("127.0.0.1:9001")
        )
        .unwrap(),
        Record::Dashboard("127.0.0.1:9001".parse().unwrap())
    );
}

#[cfg(feature = "dashboard")]
#[test]
fn should_keep_history_without_a_listener_when_listen_is_off_in_the_environment() {
    assert_eq!(
        resolve_record(None, None, Some("off")).unwrap(),
        Record::History
    );
    assert_eq!(
        resolve_record(Some("record nothing\n"), None, Some("off")).unwrap(),
        Record::Nothing
    );
}

#[test]
fn should_reject_an_environment_record_when_its_value_is_not_a_record_value() {
    assert!(resolve_record(None, Some("all"), None).is_err());
}

#[test]
fn should_rewrite_only_the_record_line_when_switchboard_config_record_is_run() {
    let before =
        "# mine\n\nrecord dashboard   # nothing | history | dashboard\nlisten 127.0.0.1:8788\n";
    assert_eq!(
        rewrite_record(before, "history"),
        "# mine\n\nrecord history # nothing | history | dashboard\nlisten 127.0.0.1:8788\n"
    );
}

#[test]
fn should_append_the_record_line_when_the_config_has_none() {
    assert_eq!(
        rewrite_record("listen 127.0.0.1:9000\n", "nothing"),
        "listen 127.0.0.1:9000\nrecord nothing\n"
    );
    assert_eq!(rewrite_record("", "history"), "record history\n");
}

#[test]
fn should_not_touch_a_comment_when_it_mentions_record() {
    assert_eq!(
        rewrite_record("# record dashboard\n", "nothing"),
        "# record dashboard\nrecord nothing\n"
    );
}

#[cfg(feature = "history")]
#[test]
fn should_write_the_config_file_and_ask_for_a_restart_when_the_command_runs() {
    let dir = temp_dir("command");
    let config = dir.join("switchboard/config");
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(&config, "record dashboard\nlisten 127.0.0.1:9000\n").unwrap();
    let output = switchboard(&config, &["config", "record", "history"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("restart"));
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "record history\nlisten 127.0.0.1:9000\n"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_create_the_config_file_when_the_command_runs_without_one() {
    let dir = temp_dir("create");
    let config = dir.join("nested/config");
    let output = switchboard(&config, &["config", "record", "nothing"]);
    assert!(output.status.success());
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "record nothing\n"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_leave_the_config_file_alone_when_the_command_gets_a_bad_value() {
    let dir = temp_dir("bad");
    let config = dir.join("config");
    std::fs::write(&config, "record history\n").unwrap();
    let output = switchboard(&config, &["config", "record", "everything"]);
    assert!(!output.status.success());
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "record history\n"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_name_the_feature_when_a_build_lacks_it() {
    let message = switchboard::config::missing_feature("dashboard").to_string();
    assert!(message.contains("dashboard feature"), "{message}");
}

#[cfg(not(feature = "dashboard"))]
#[test]
fn should_name_the_missing_feature_when_the_config_asks_for_the_dashboard_in_a_build_without_it() {
    let error = resolve_record(Some("record dashboard\n"), None, None).unwrap_err();
    assert!(error.to_string().contains("dashboard feature"), "{error}");
    let error = resolve_record(Some("record dashboard\n"), None, Some("off")).unwrap_err();
    assert!(error.to_string().contains("dashboard feature"), "{error}");
}

#[cfg(not(feature = "history"))]
#[test]
fn should_name_the_missing_feature_when_the_config_asks_for_history_in_a_build_without_it() {
    let error = resolve_record(Some("record history\n"), None, None).unwrap_err();
    assert!(error.to_string().contains("history feature"), "{error}");
}

#[cfg(not(feature = "dashboard"))]
#[test]
fn should_refuse_to_write_a_record_value_when_the_build_lacks_its_feature() {
    let dir = temp_dir("lacks");
    let config = dir.join("config");
    let output = switchboard(&config, &["config", "record", "dashboard"]);
    assert!(!output.status.success());
    assert!(!config.exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_fall_back_to_the_largest_record_the_build_has_when_no_config_file_exists() {
    let record = resolve_record(None, None, None).unwrap();
    #[cfg(feature = "dashboard")]
    assert_eq!(record, Record::Dashboard(default_address()));
    #[cfg(all(feature = "history", not(feature = "dashboard")))]
    assert_eq!(record, Record::History);
    #[cfg(not(feature = "history"))]
    assert_eq!(record, Record::Nothing);
}
