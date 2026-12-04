//! Input idle and active edges from Wayland (`ext-idle-notify`).

use crate::model::events::{Event, EventKind};
use std::time::Duration;
use tokio::sync::mpsc;
use wayland_client::{
    ConnectError, Connection, Dispatch, Proxy, QueueHandle,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

pub const TIMEOUT_MS: u32 = 5_000;

const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Raw {
    Idled,
    Resumed,
}

#[derive(Debug, Default)]
pub struct Edges {
    last: Option<(bool, i64)>,
}

impl Edges {
    pub fn push(&mut self, raw: Raw, now: i64, timeout_ms: u32) -> Option<(bool, i64)> {
        let (active, at) = match raw {
            Raw::Idled => (false, now - i64::from(timeout_ms)),
            Raw::Resumed => (true, now),
        };
        if let Some((last_active, last_at)) = self.last {
            if last_active == active {
                return None;
            }
            let edge = (active, at.max(last_at));
            self.last = Some(edge);
            return Some(edge);
        }
        self.last = Some((active, at));
        Some((active, at))
    }
}

pub fn spawn(events: mpsc::Sender<Event>) {
    let spawned = std::thread::Builder::new()
        .name("input-idle".into())
        .spawn(move || run(events));
    if let Err(error) = spawned {
        eprintln!("switchboard: input idle watcher not started: {error}");
    }
}

fn run(events: mpsc::Sender<Event>) {
    let mut backoff = BACKOFF_START;
    let mut connected_before = false;
    loop {
        match watch(&events, &mut connected_before) {
            Outcome::Stop => return,
            Outcome::Reconnect(ran) => {
                if ran {
                    backoff = BACKOFF_START;
                }
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(BACKOFF_MAX);
            }
        }
    }
}

enum Outcome {
    Stop,
    Reconnect(bool),
}

fn watch(events: &mpsc::Sender<Event>, connected_before: &mut bool) -> Outcome {
    let conn = match Connection::connect_to_env() {
        Ok(conn) => conn,
        Err(error) => {
            if *connected_before && !matches!(error, ConnectError::NoWaylandLib) {
                return Outcome::Reconnect(false);
            }
            eprintln!("switchboard: input idle watcher disabled, no Wayland display: {error}");
            return Outcome::Stop;
        }
    };
    let (globals, mut queue) = match registry_queue_init::<State>(&conn) {
        Ok(pair) => pair,
        Err(_) => return Outcome::Reconnect(false),
    };
    let qh = queue.handle();
    let Ok(notifier) = globals.bind::<ExtIdleNotifierV1, _, _>(&qh, 1..=2, ()) else {
        eprintln!(
            "switchboard: input idle watcher disabled, compositor lacks ext_idle_notifier_v1"
        );
        return Outcome::Stop;
    };
    let Ok(seat) = globals.bind::<WlSeat, _, _>(&qh, 1..=1, ()) else {
        return Outcome::Reconnect(false);
    };
    let _notification = match notifier.version() {
        1 => notifier.get_idle_notification(TIMEOUT_MS, &seat, &qh, ()),
        _ => notifier.get_input_idle_notification(TIMEOUT_MS, &seat, &qh, ()),
    };
    *connected_before = true;
    let mut state = State {
        events: events.clone(),
        edges: Edges::default(),
        closed: false,
    };
    loop {
        if queue.blocking_dispatch(&mut state).is_err() {
            return Outcome::Reconnect(true);
        }
        if state.closed {
            return Outcome::Stop;
        }
    }
}

struct State {
    events: mpsc::Sender<Event>,
    edges: Edges,
    closed: bool,
}

impl State {
    fn raw(&mut self, raw: Raw) {
        let now = chrono::Utc::now().timestamp_millis();
        let Some((active, at)) = self.edges.push(raw, now, TIMEOUT_MS) else {
            return;
        };
        let event = Event {
            at,
            kind: EventKind::Input { active },
        };
        if self.events.blocking_send(event).is_err() {
            self.closed = true;
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => state.raw(Raw::Idled),
            ext_idle_notification_v1::Event::Resumed => state.raw(Raw::Resumed),
            _ => {}
        }
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: wayland_client::protocol::wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtIdleNotifierV1,
        _: <ExtIdleNotifierV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_backdate_the_idle_edge_by_the_timeout_when_the_compositor_reports_idle() {
        let mut edges = Edges::default();
        edges.push(Raw::Resumed, 1_000, 5_000);
        assert_eq!(edges.push(Raw::Idled, 20_000, 5_000), Some((false, 15_000)));
    }

    #[test]
    fn should_drop_a_repeated_active_edge_when_no_idle_came_between() {
        let mut edges = Edges::default();
        assert_eq!(edges.push(Raw::Resumed, 1_000, 5_000), Some((true, 1_000)));
        assert_eq!(edges.push(Raw::Resumed, 2_000, 5_000), None);
    }

    #[test]
    fn should_emit_the_idle_edge_when_no_active_edge_came_before() {
        let mut edges = Edges::default();
        assert_eq!(edges.push(Raw::Idled, 20_000, 5_000), Some((false, 15_000)));
    }

    #[test]
    fn should_drop_a_repeated_idle_edge_when_no_resume_came_between() {
        let mut edges = Edges::default();
        edges.push(Raw::Idled, 20_000, 5_000);
        assert_eq!(edges.push(Raw::Idled, 40_000, 5_000), None);
    }

    #[test]
    fn should_not_stamp_an_edge_before_the_previous_one_when_the_clock_goes_backwards() {
        let mut edges = Edges::default();
        edges.push(Raw::Resumed, 100_000, 5_000);
        assert_eq!(
            edges.push(Raw::Idled, 90_000, 5_000),
            Some((false, 100_000))
        );
        assert_eq!(
            edges.push(Raw::Resumed, 50_000, 5_000),
            Some((true, 100_000))
        );
    }

    #[test]
    fn should_not_stamp_the_idle_edge_before_the_resume_when_idle_follows_within_the_timeout() {
        let mut edges = Edges::default();
        edges.push(Raw::Resumed, 10_000, 5_000);
        assert_eq!(edges.push(Raw::Idled, 12_000, 5_000), Some((false, 10_000)));
    }

    #[test]
    #[ignore]
    fn watch_edges_for_thirty_seconds() {
        let (tx, mut rx) = mpsc::channel(16);
        spawn(tx);
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if let Ok(event) = rx.try_recv() {
                eprintln!("{} {:?}", chrono::Utc::now().timestamp_millis(), event);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
