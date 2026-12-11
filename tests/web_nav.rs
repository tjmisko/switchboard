#![cfg(feature = "dashboard")]

use switchboard::web::{nav_command, same_origin};

#[test]
fn should_allow_a_post_when_the_origin_is_the_dashboard_itself() {
    assert!(same_origin("http://127.0.0.1:8788", "127.0.0.1:8788"));
    assert!(same_origin("http://localhost:8788", "localhost:8788"));
    assert!(same_origin("http://[::1]:8788", "[::1]:8788"));
}

#[test]
fn should_refuse_a_post_when_the_origin_is_missing_or_another_page() {
    for (origin, host) in [
        ("", "127.0.0.1:8788"),
        ("null", "127.0.0.1:8788"),
        ("https://evil.example", "127.0.0.1:8788"),
        ("http://127.0.0.1:3000", "127.0.0.1:8788"),
        ("http://localhost:8788", "127.0.0.1:8788"),
        ("https://127.0.0.1:8788", "127.0.0.1:8788"),
        ("http://127.0.0.1:8788/", "127.0.0.1:8788"),
        ("http://evil.example:8788", "evil.example:8788"),
        ("http://", ""),
    ] {
        assert!(!same_origin(origin, host), "{origin} -> {host}");
    }
}

#[test]
fn should_map_the_plain_verbs_when_the_path_names_one() {
    assert_eq!(
        nav_command("/api/nav/attention").as_deref(),
        Some("attention")
    );
    assert_eq!(nav_command("/api/nav/next").as_deref(), Some("next"));
    assert_eq!(nav_command("/api/nav/prev?x=1").as_deref(), Some("prev"));
}

#[test]
fn should_decode_the_selector_when_the_path_asks_for_focus() {
    assert_eq!(
        nav_command("/api/nav/focus/1234%3A5678").as_deref(),
        Some("focus 1234:5678")
    );
    assert_eq!(
        nav_command("/api/nav/focus/host%2Fsession%20a").as_deref(),
        Some("focus host/session a")
    );
}

#[test]
fn should_refuse_when_the_path_is_not_a_navigation_command() {
    for path in [
        "/api/nav/",
        "/api/nav/cycle",
        "/api/nav/mode%20all",
        "/api/nav/metrics",
        "/api/nav/focus/",
        "/api/nav/focus/a%0Amode%20all",
        "/api/nav/focus/a%0D",
        "/api/nav/focus/a%00",
        "/api/nav/focus/%ZZ",
        "/api/nav/focus/%ff",
        "/api/navattention",
        "/api/live",
    ] {
        assert_eq!(nav_command(path), None, "{path}");
    }
}
