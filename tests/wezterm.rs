mod common;

use std::process::Command;

fn root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn should_pass_the_lua_module_tests_when_lua_is_installed() {
    let dir = root().join("integrations/wezterm");
    let Ok(output) = Command::new("lua")
        .arg(dir.join("switchboard_test.lua"))
        .arg(dir.join("switchboard.lua"))
        .output()
    else {
        return;
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn should_print_two_setup_lines_when_installing_the_wezterm_target() {
    let output = Command::new("bash")
        .arg(root().join("scripts/install-hooks.sh"))
        .arg("wezterm")
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("switchboard.lua"));
    assert!(text.contains("switchboard.setup {"));
    assert!(text.contains("format_window_title"));
}

#[test]
fn should_not_touch_any_file_when_installing_the_wezterm_target() {
    let home = common::scratch(format!("switchboard-wez-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let output = Command::new("bash")
        .arg(root().join("scripts/install-hooks.sh"))
        .arg("wezterm")
        .env("HOME", &home)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
    std::fs::remove_dir_all(&home).unwrap();
}
