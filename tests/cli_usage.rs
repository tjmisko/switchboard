use switchboard::cli::USAGE;

#[cfg(target_os = "linux")]
#[test]
fn should_offer_waybar_serve_when_built_for_linux() {
    assert!(USAGE.contains("waybar serve"));
    assert!(!USAGE.contains("keys"));
    assert!(!USAGE.contains(" ui"));
}

#[cfg(target_os = "macos")]
#[test]
fn should_not_offer_waybar_serve_when_built_for_macos() {
    assert!(!USAGE.contains("waybar serve"));
    assert!(USAGE.contains("keys | ui"));
}
