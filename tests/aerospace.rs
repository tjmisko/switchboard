use serde_json::json;
use std::time::Duration;
use switchboard::wm::{
    AeroWindow, aerospace_window_for, app_address, ax_address, follow_aerospace_events,
    parse_aerospace_focused, parse_aerospace_windows,
};
use tokio::sync::{Notify, watch};

fn window(id: u32, pid: i32, title: &str, workspace: &str) -> AeroWindow {
    AeroWindow {
        id,
        pid,
        title: title.into(),
        workspace: workspace.into(),
    }
}

#[test]
fn should_read_every_window_when_aerospace_lists_json() {
    let listed = json!([
        {"window-id": 28218, "app-pid": 500, "window-title": "agent [sbw:500:3]", "workspace": "2"},
        {"window-id": 41, "app-pid": 600, "window-title": "Mail", "workspace": "M"},
    ]);
    assert_eq!(
        parse_aerospace_windows(&listed),
        [
            window(28218, 500, "agent [sbw:500:3]", "2"),
            window(41, 600, "Mail", "M"),
        ]
    );
}

#[test]
fn should_read_ids_given_as_strings_when_aerospace_quotes_numbers() {
    let listed =
        json!([{"window-id": "7", "app-pid": "500", "window-title": "a", "workspace": "1"}]);
    assert_eq!(parse_aerospace_windows(&listed), [window(7, 500, "a", "1")]);
}

#[test]
fn should_skip_entries_when_an_id_or_pid_is_missing_or_invalid() {
    let listed = json!([
        {"app-pid": 500, "window-title": "no id"},
        {"window-id": 3, "window-title": "no pid"},
        {"window-id": 0, "app-pid": 500},
        {"window-id": 4, "app-pid": -1},
        {"window-id": "4x", "app-pid": 500},
        {"window-id": 4294967296u64, "app-pid": 500},
        {"window-id": 5, "app-pid": 500},
        "not an object",
    ]);
    assert_eq!(parse_aerospace_windows(&listed), [window(5, 500, "", "")]);
}

#[test]
fn should_list_nothing_when_the_output_is_not_an_array() {
    assert!(parse_aerospace_windows(&json!({"window-id": 1, "app-pid": 2})).is_empty());
    assert!(parse_aerospace_windows(&json!(null)).is_empty());
}

#[test]
fn should_read_the_focused_window_when_aerospace_lists_exactly_one() {
    let one = json!([{"window-id": 9, "app-pid": 500, "window-title": "a [sbw:500:1]", "workspace": "3"}]);
    assert_eq!(
        parse_aerospace_focused(&one),
        Some(window(9, 500, "a [sbw:500:1]", "3"))
    );
    assert_eq!(parse_aerospace_focused(&json!([])), None);
    let two = json!([
        {"window-id": 9, "app-pid": 500},
        {"window-id": 10, "app-pid": 500},
    ]);
    assert_eq!(parse_aerospace_focused(&two), None);
}

#[test]
fn should_find_the_marked_window_when_it_is_on_another_workspace() {
    let windows = [
        window(10, 500, "shell [sbw:500:1]", "1"),
        window(11, 500, "agent [sbw:500:2]", "4"),
        window(12, 600, "agent [sbw:500:2]", "4"),
    ];
    assert_eq!(
        aerospace_window_for(&windows, &ax_address(500, "[sbw:500:2]")),
        Some(11)
    );
}

#[test]
fn should_find_nothing_when_no_window_carries_the_marker() {
    let windows = [window(10, 500, "shell [sbw:500:1]", "1")];
    assert_eq!(
        aerospace_window_for(&windows, &ax_address(500, "[sbw:500:9]")),
        None
    );
    assert_eq!(
        aerospace_window_for(&windows, &ax_address(500, "not a marker")),
        None
    );
}

#[test]
fn should_find_nothing_when_two_windows_carry_the_same_marker() {
    let windows = [
        window(10, 500, "a [sbw:500:2]", "1"),
        window(11, 500, "b [sbw:500:2]", "2"),
    ];
    assert_eq!(
        aerospace_window_for(&windows, &ax_address(500, "[sbw:500:2]")),
        None
    );
}

#[test]
fn should_find_the_apps_window_when_an_app_level_address_has_one() {
    let windows = [window(10, 500, "only", "3"), window(11, 600, "x", "1")];
    assert_eq!(aerospace_window_for(&windows, &app_address(500)), Some(10));
    assert_eq!(aerospace_window_for(&windows, &app_address(700)), None);
}

#[test]
fn should_take_the_first_listed_window_when_an_app_level_address_has_several() {
    let windows = [
        window(11, 600, "x", "4"),
        window(10, 500, "only", "3"),
        window(12, 600, "y", "2"),
    ];
    assert_eq!(aerospace_window_for(&windows, &app_address(600)), Some(11));
}

fn events(text: &'static str) -> tokio::io::Lines<&'static [u8]> {
    use tokio::io::AsyncBufReadExt;
    text.as_bytes().lines()
}

#[tokio::test]
async fn should_publish_the_latest_address_when_aerospace_sends_events() {
    let changed = Notify::new();
    let (active, seen) = watch::channel(None);
    let mut answers = ["ax:500:[sbw:500:1]", "pid:600"].into_iter();
    let next = || std::future::ready(answers.next().map(String::from));
    follow_aerospace_events(
        events("focus-changed\nfocus-changed\n"),
        next,
        &changed,
        &active,
    )
    .await;
    assert_eq!(seen.borrow().as_deref(), Some("pid:600"));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), changed.notified())
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn should_return_so_sampling_takes_over_when_the_event_stream_ends() {
    let changed = Notify::new();
    let (active, seen) = watch::channel(Some("pid:1".to_owned()));
    let mut asked = 0;
    let next = || {
        asked += 1;
        std::future::ready(None)
    };
    let followed = follow_aerospace_events(events(""), next, &changed, &active);
    tokio::time::timeout(Duration::from_secs(1), followed)
        .await
        .expect("returned when the stream ended");
    assert_eq!(asked, 0);
    assert_eq!(seen.borrow().as_deref(), Some("pid:1"));
}

#[test]
fn should_find_nothing_when_the_address_is_not_a_desktop_address() {
    let windows = [window(10, 500, "a [sbw:500:2]", "1")];
    for address in ["", "0x10", "pid:", "pid:abc", "ax:500", "ax:500:"] {
        assert_eq!(aerospace_window_for(&windows, address), None, "{address}");
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::window;
    use switchboard::{
        terminal::{AppWindows, TerminalApp},
        wm::{aerospace_ax_windows, terminal_windows},
    };

    #[test]
    fn should_list_windows_on_every_workspace_when_aerospace_supplies_them() {
        let listed = [
            window(10, 500, "shell [sbw:500:1]", "1"),
            window(11, 500, "agent [sbw:500:2]", "4"),
            window(12, 600, "Mail", "M"),
        ];
        let apps = [TerminalApp {
            pid: 500,
            class: "wezterm",
            windows: AppWindows::Marked,
        }];
        let windows = terminal_windows(&apps, Some(500), |pid| {
            aerospace_ax_windows(&listed, pid, Some(11))
        });
        let addresses: Vec<(&str, bool)> = windows
            .iter()
            .map(|w| (w.address.as_str(), w.focused))
            .collect();
        assert_eq!(
            addresses,
            [
                ("ax:500:[sbw:500:1]", false),
                ("ax:500:[sbw:500:2]", true),
                ("pid:500", false),
            ]
        );
    }
}
