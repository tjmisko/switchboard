#![cfg(target_os = "linux")]
mod common;

use switchboard::wm::Wm;

#[test]
fn should_detect_no_window_manager_when_no_session_variable_is_set_and_no_socket_exists() {
    let dir = common::scratch(format!("switchboard-wm-detect-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // Safe: this binary holds one test, so nothing else reads the environment.
    unsafe {
        for var in [
            "HYPRLAND_INSTANCE_SIGNATURE",
            "SWAYSOCK",
            "I3SOCK",
            "NIRI_SOCKET",
            "DISPLAY",
        ] {
            std::env::remove_var(var);
        }
        std::env::set_var("XDG_RUNTIME_DIR", &dir);
    }
    assert_eq!(Wm::detect(), None);
    std::fs::remove_dir_all(dir).unwrap();
}
