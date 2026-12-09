use serde_json::json;
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};
use switchboard::terminal::{
    PaneHandle, Terminal,
    applescript::{DENIED_BACKOFF, Grant, is_bundle_executable, nested_panes, run, script_args},
};

const DENIED: &str = "execution error: Not authorized to send Apple events to Ghostty. (-1743)";

fn handle(tty: &str) -> PaneHandle {
    PaneHandle::HerdrApp {
        socket: "/nowhere".into(),
        terminal: tty.into(),
        pane: String::new(),
    }
}

fn shell(grant: &Grant, script: &str) -> io::Result<Vec<u8>> {
    tokio::runtime::Runtime::new().unwrap().block_on(run(
        Path::new("/bin/sh"),
        grant,
        &["-c", script],
        Duration::from_secs(5),
    ))
}

#[test]
fn should_back_off_when_the_automation_grant_is_denied() {
    let grant = Grant::new("Ghostty");
    let now = Instant::now();
    assert!(grant.check(now).is_ok());
    let error = grant.failed(DENIED, now);
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    let held = grant.check(now + Duration::from_secs(1)).unwrap_err();
    assert_eq!(held.kind(), io::ErrorKind::PermissionDenied);
    assert!(held.to_string().contains("Ghostty"));
    assert!(
        grant
            .check(now + DENIED_BACKOFF - Duration::from_millis(1))
            .is_err()
    );
    assert!(grant.check(now + DENIED_BACKOFF).is_ok());
}

#[test]
fn should_not_back_off_when_a_script_fails_for_another_reason() {
    let grant = Grant::new("iTerm2");
    let now = Instant::now();
    let error = grant.failed("execution error: Can't get window 1. (-1719)\n", now);
    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(error.to_string().ends_with("(-1719)"));
    assert!(grant.check(now).is_ok());
}

#[test]
fn should_back_off_when_osascript_exits_with_the_denied_error() {
    let grant = Grant::new("Ghostty");
    let error = shell(&grant, &format!("echo '{DENIED}' >&2; exit 1")).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(
        grant.check(Instant::now()).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn should_return_stdout_and_hold_nothing_when_osascript_succeeds() {
    let grant = Grant::new("Ghostty");
    assert_eq!(shell(&grant, "printf true").unwrap(), b"true");
    assert!(grant.check(Instant::now()).is_ok());
}

#[test]
fn should_not_wait_on_stdin_when_the_script_reads_it() {
    let grant = Grant::new("Ghostty");
    assert_eq!(shell(&grant, "cat; printf done").unwrap(), b"done");
}

#[test]
fn should_keep_a_held_error_kind_and_message_when_a_terminal_holds_for_another_reason() {
    let grant = Grant::new("Ghostty");
    let now = Instant::now();
    grant.hold(
        now + Duration::from_secs(600),
        io::ErrorKind::Unsupported,
        "too old".into(),
    );
    let error = grant.check(now).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert_eq!(error.to_string(), "too old");
}

#[test]
fn should_list_a_pane_per_terminal_when_tabs_hold_splits() {
    let list = json!({
        "id": [[["a", "b"]], [["c"], ["d"]]],
        "tty": [[["/dev/tty", "/dev/null"]], [["/dev/zero"], ["/dev/random"]]],
        "current": "b"
    });
    let panes = nested_panes(&list, 500, Terminal::HerdrApp, handle);
    let handles: Vec<_> = panes.iter().map(|p| p.handle.clone()).collect();
    assert_eq!(
        handles,
        [
            handle("/dev/tty"),
            handle("/dev/null"),
            handle("/dev/zero"),
            handle("/dev/random")
        ]
    );
    assert_eq!(
        panes.iter().map(|p| p.focused).collect::<Vec<_>>(),
        [false, true, false, false]
    );
    assert_eq!(
        panes.iter().map(|p| p.tab).collect::<Vec<_>>(),
        [0, 0, 0, 1]
    );
    assert_eq!(
        panes.iter().map(|p| p.col).collect::<Vec<_>>(),
        [0, 1, 0, 0]
    );
    assert!(
        panes
            .iter()
            .all(|p| p.window == switchboard::route::WindowHint::Pid(500))
    );
}

#[test]
fn should_focus_no_pane_when_the_current_id_is_null_or_missing() {
    let list = json!({"id": [[[null]]], "tty": [[["/dev/tty"]]], "current": null});
    let panes = nested_panes(&list, 1, Terminal::HerdrApp, handle);
    assert_eq!(panes.len(), 1);
    assert!(!panes[0].focused);
    let list = json!({"id": [[[7]]], "tty": [[["/dev/tty"]]]});
    assert!(!nested_panes(&list, 1, Terminal::HerdrApp, handle)[0].focused);
}

#[test]
fn should_compare_ids_by_value_when_ids_are_numbers() {
    let list = json!({"id": [[[7, 8]]], "tty": [[["/dev/tty", "/dev/null"]]], "current": 8});
    let focused: Vec<bool> = nested_panes(&list, 1, Terminal::HerdrApp, handle)
        .iter()
        .map(|p| p.focused)
        .collect();
    assert_eq!(focused, [false, true]);
}

#[test]
fn should_skip_entries_when_the_listing_is_malformed_or_ragged() {
    let list = json!({
        "id": [[["a"]]],
        "tty": [[["/dev/tty", 5, "", "/no/such/tty", null]], "x", [null], [[]]],
        "current": "a"
    });
    let panes = nested_panes(&list, 9, Terminal::HerdrApp, handle);
    assert_eq!(panes.len(), 1);
    assert!(panes[0].focused);
    for list in [
        json!({}),
        json!(null),
        json!({"tty": null}),
        json!({"tty": []}),
        json!([]),
    ] {
        assert!(nested_panes(&list, 9, Terminal::HerdrApp, handle).is_empty());
    }
}

#[test]
fn should_accept_only_a_bundle_executable_when_a_process_has_the_name() {
    assert!(is_bundle_executable(
        "/Applications/Ghostty.app/Contents/MacOS/ghostty",
        "ghostty"
    ));
    assert!(is_bundle_executable(
        "/Applications/iTerm.app/Contents/MacOS/iTerm2",
        "iTerm2"
    ));
    assert!(is_bundle_executable(
        "/Users/user/Applications/iTerm2.app/Contents/MacOS/iTerm2",
        "iTerm2"
    ));
    assert!(!is_bundle_executable(
        "/opt/homebrew/bin/ghostty",
        "ghostty"
    ));
    assert!(!is_bundle_executable("ghostty", "ghostty"));
    assert!(!is_bundle_executable(
        "/.app/Contents/MacOS/ghostty",
        "ghostty"
    ));
    assert!(!is_bundle_executable(
        "/Applications/Ghostty.app/Contents/MacOS/ghostty-helper",
        "ghostty"
    ));
    assert!(!is_bundle_executable(
        "/Applications/Ghostty.app/Contents/Resources/ghostty",
        "ghostty"
    ));
    assert!(!is_bundle_executable("", "ghostty"));
}

#[test]
fn should_pass_each_line_as_an_expression_before_the_arguments_when_building_a_script() {
    assert_eq!(
        script_args(&["on run argv", "end run"], &["-e", "/dev/ttys005"]),
        ["-e", "on run argv", "-e", "end run", "-e", "/dev/ttys005"]
    );
}
