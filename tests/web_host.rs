#![cfg(feature = "dashboard")]

use switchboard::web::local_host;

#[test]
fn should_answer_when_the_host_header_names_loopback() {
    for host in [
        "127.0.0.1:8788",
        "127.0.0.1",
        "localhost:8788",
        "LOCALHOST",
        "[::1]:8788",
        "[::1]",
        "127.0.0.2:80",
    ] {
        assert!(local_host(host), "{host}");
    }
}

#[test]
fn should_refuse_when_the_host_header_is_missing_or_names_another_site() {
    for host in [
        "",
        "evil.example:8788",
        "evil.example",
        "192.168.1.5:8788",
        "localhost.evil.example",
        "127.0.0.1.evil.example:8788",
        "[::1].evil.example",
        "[2001:db8::1]:8788",
    ] {
        assert!(!local_host(host), "{host}");
    }
}
