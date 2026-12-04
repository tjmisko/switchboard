use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use switchboard::{
    nav::focus::{app_level_with, exact_window_with},
    route::{Route, join},
    terminal::parse_wezterm_panes,
    wm::{Window, app_address},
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
    let panes = parse_wezterm_panes(
        &json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]),
        Some(100),
        None,
        None,
    );
    join(&panes, &[window]).into_values().next().unwrap()
}

type Log = Arc<Mutex<Vec<String>>>;

fn recording(
    log: &Log,
    name: &'static str,
) -> impl Fn(String) -> std::future::Ready<std::io::Result<()>> {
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
    app_level_with(&route, |p| pane(p.tty.to_string()), |_| false, window)
        .await
        .unwrap();
    assert_eq!(
        *log.lock().unwrap(),
        [
            format!("pane {}", route.pane().tty),
            "window pid:100".to_string()
        ]
    );
}

#[tokio::test]
async fn should_not_activate_the_app_when_a_panes_terminal_raises_its_own_window() {
    let (route, log) = (route(), Log::default());
    let pane = recording(&log, "pane");
    let window = recording(&log, "window");
    app_level_with(&route, |p| pane(p.tty.to_string()), |_| true, window)
        .await
        .unwrap();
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
    assert!(
        finished.is_ok_and(|result| result.is_ok()),
        "each side waited for the other"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn should_poll_the_route_when_the_strategy_is_app_level() {
    use switchboard::{nav::focus::Confirm, wm::Wm};
    assert_eq!(
        Wm::Accessibility.focus_strategy().confirm(),
        Confirm::PollRoute
    );
}

#[cfg(target_os = "linux")]
mod linux {
    use serde_json::json;
    use std::time::Duration;
    use switchboard::{
        nav::{Confirmations, focus::Confirm},
        wm::{Wm, desktop_changed},
    };

    #[test]
    fn should_confirm_on_the_active_window_event_when_the_strategy_is_exact_window() {
        assert_eq!(
            Wm::Hyprland.focus_strategy().confirm(),
            Confirm::ActiveWindowEvent
        );
    }

    #[test]
    fn should_keep_the_published_wm_names_when_a_backend_is_named() {
        let names = [Wm::Hyprland, Wm::X11, Wm::I3].map(Wm::name);
        assert_eq!(names, ["hyprland", "x11", "i3"]);
    }

    #[test]
    fn should_record_a_dispatch_as_confirmed_when_the_desktop_reports_nothing() {
        assert_eq!(Wm::I3.focus_strategy().confirm(), Confirm::Assume);
        assert_eq!(Wm::X11.focus_strategy().confirm(), Confirm::Assume);
        let mut confirmations = Confirmations::default();
        confirmations.assume(700, 42);
        assert_eq!(
            confirmations.samples[0],
            json!({"dispatch_us": 700, "verified_us": 700, "pid": 42})
        );
        assert_eq!(confirmations.failures, 0);
        assert!(confirmations.deadline().is_none());
    }

    fn detections(answers: Vec<Option<Wm>>) -> impl FnMut() -> std::future::Ready<Option<Wm>> {
        let mut answers = answers.into_iter();
        move || std::future::ready(answers.next().expect("polled past the script"))
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn should_exit_with_both_desktop_names_when_a_different_desktop_is_detected_later() {
        let script = vec![Some(Wm::Hyprland), Some(Wm::I3), Some(Wm::I3)];
        let message =
            desktop_changed(Wm::Hyprland, detections(script), Duration::from_millis(1)).await;
        assert!(
            message.contains("Hyprland") && message.contains("I3"),
            "{message}"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn should_keep_the_desktop_when_a_different_answer_comes_only_once() {
        let script = vec![
            Some(Wm::I3),
            None,
            Some(Wm::X11),
            Some(Wm::I3),
            Some(Wm::I3),
        ];
        let message =
            desktop_changed(Wm::Hyprland, detections(script), Duration::from_millis(1)).await;
        assert!(message.contains("I3"), "{message}");
    }
}
