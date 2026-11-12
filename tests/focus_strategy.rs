use switchboard::{
    nav::focus::{app_level_with, exact_window_with},
    route::{Route, join},
    terminal::parse_wezterm_panes,
    wm::{Window, app_address},
};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

fn route() -> Route {
    let window = Window {
        address: app_address(100),
        pid: 100,
        class: "wezterm".into(),
        title: String::new(),
        tag: Some("[sbw:100:*]".into()),
        workspace: 0,
        at: (0, 0),
        focused: false,
    };
    let panes = parse_wezterm_panes(&json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]), Some(100), None, None);
    join(&panes, &[window]).into_values().next().unwrap()
}

type Log = Arc<Mutex<Vec<String>>>;

fn recording(log: &Log, name: &'static str) -> impl Fn(String) -> std::future::Ready<std::io::Result<()>> {
    let log = log.clone();
    move |what| {
        log.lock().unwrap().push(format!("{name} {what}"));
        std::future::ready(Ok(()))
    }
}

#[tokio::test]
async fn should_activate_the_pane_before_the_app_when_the_strategy_is_app_level() {
    let (route, log) = (route(), Log::default());
    let pane = recording(&log, "pane");
    let window = recording(&log, "window");
    app_level_with(&route, |p| pane(p.tty.to_string()), |_| false, window).await.unwrap();
    assert_eq!(*log.lock().unwrap(), [format!("pane {}", route.pane().tty), "window pid:100".to_string()]);
}

#[tokio::test]
async fn should_not_activate_the_app_when_a_panes_terminal_raises_its_own_window() {
    let (route, log) = (route(), Log::default());
    let pane = recording(&log, "pane");
    let window = recording(&log, "window");
    app_level_with(&route, |p| pane(p.tty.to_string()), |_| true, window).await.unwrap();
    assert_eq!(*log.lock().unwrap(), [format!("pane {}", route.pane().tty)]);
}

#[tokio::test]
async fn should_activate_the_pane_and_window_together_when_the_strategy_is_exact_window() {
    let route = route();
    let both = Arc::new(tokio::sync::Barrier::new(2));
    let (for_pane, for_window) = (both.clone(), both);
    let together = exact_window_with(
        &route,
        |_| {
            let barrier = for_pane.clone();
            async move {
                barrier.wait().await;
                Ok(())
            }
        },
        |_| async move {
            for_window.wait().await;
            Ok(())
        },
    );
    let finished = tokio::time::timeout(Duration::from_secs(2), together).await;
    assert!(finished.is_ok_and(|result| result.is_ok()), "each side waited for the other");
}

#[cfg(target_os = "macos")]
#[test]
fn should_poll_the_route_when_the_strategy_is_app_level() {
    use switchboard::{nav::focus::Confirm, wm::Wm};
    assert_eq!(Wm::MacOS.focus_strategy().confirm(), Confirm::PollRoute);
}

#[cfg(target_os = "linux")]
mod linux {
    use switchboard::{
        nav::{Confirmations, focus::Confirm},
        wm::Wm,
    };
    use serde_json::json;

    #[test]
    fn should_confirm_on_the_active_window_event_when_the_strategy_is_exact_window() {
        assert_eq!(Wm::Hyprland.focus_strategy().confirm(), Confirm::ActiveWindowEvent);
    }

    #[test]
    fn should_record_a_dispatch_as_confirmed_when_the_desktop_reports_nothing() {
        assert_eq!(Wm::I3.focus_strategy().confirm(), Confirm::Assume);
        assert_eq!(Wm::X11.focus_strategy().confirm(), Confirm::Assume);
        let mut confirmations = Confirmations::default();
        confirmations.assume(700, 42);
        assert_eq!(confirmations.samples[0], json!({"dispatch_us": 700, "verified_us": 700, "pid": 42}));
        assert_eq!(confirmations.failures, 0);
        assert!(confirmations.deadline().is_none());
    }
}
