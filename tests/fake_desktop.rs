use std::{io, sync::Mutex};
use switchboard::{
    nav::focus::FocusStrategy,
    route::Route,
    wm::{Desktop, Window},
};

#[cfg(any(target_os = "linux", windows))]
const STRATEGY: FocusStrategy = FocusStrategy::ExactWindow;
#[cfg(target_os = "macos")]
const STRATEGY: FocusStrategy = FocusStrategy::AppLevel;

struct FakeDesktop {
    windows: Vec<Window>,
    focused: Mutex<Vec<String>>,
}

impl Desktop for &FakeDesktop {
    fn strategy(self) -> FocusStrategy {
        STRATEGY
    }

    async fn windows(self) -> io::Result<Vec<Window>> {
        Ok(self.windows.clone())
    }

    async fn active(self) -> io::Result<Option<String>> {
        Ok(self.focused.lock().unwrap().last().cloned())
    }

    async fn focus(self, address: &str) -> io::Result<()> {
        self.focused.lock().unwrap().push(address.into());
        Ok(())
    }
}

fn window(address: &str, pid: i32) -> Window {
    Window {
        address: address.into(),
        pid,
        class: "wezterm".into(),
        title: String::new(),
        tag: None,
        workspace: 1,
        at: (0, 0),
        focused: false,
    }
}

#[tokio::test]
async fn should_focus_the_routes_window_when_the_desktop_is_a_fake() {
    let desktop = FakeDesktop {
        windows: vec![window("0x1", 100), window("0x2", 200)],
        focused: Mutex::default(),
    };
    let fake = &desktop;
    let windows = fake.windows().await.unwrap();
    // No panes: activating one would reach a real terminal.
    let route = Route {
        chain: Vec::new(),
        window: windows[1].clone(),
    };
    fake.strategy().dispatch(fake, &route, false).await.unwrap();
    assert_eq!(fake.active().await.unwrap().as_deref(), Some("0x2"));
    assert_eq!(*desktop.focused.lock().unwrap(), ["0x2"]);
}
