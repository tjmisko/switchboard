#![cfg(target_os = "linux")]

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use switchboard::{
    Harness,
    model::agents::AgentKey,
    model::live::{LiveView, Target},
    model::location::Location,
    model::status::Status,
    nav::{
        Done, Map, Nav,
        commands::{Command, Verb},
    },
    process::ProcessKey,
    remote,
    wm::Wm,
};
use tokio::sync::{mpsc, oneshot, watch};

struct Harnessed {
    nav: Nav,
    done: mpsc::UnboundedReceiver<Done>,
    focused: watch::Receiver<Option<AgentKey>>,
    _desktop: watch::Sender<Option<Wm>>,
}

fn key(pid: i32) -> AgentKey {
    ProcessKey {
        pid,
        starttime: 1,
        boot: 1,
    }
    .into()
}

fn target(pid: i32) -> Target {
    Target {
        key: key(pid),
        location: Some(Location::Tty(pid)),
        title: String::new(),
        project: String::new(),
        session: None,
        observed_at: 0,
        status: Status::Idle,
        suspended: false,
        status_since: 0,
        harness: Harness::Claude,
        cwd: None,
        children: 0,
        children_seen: 0,
        place: None,
        provider: None,
        model: None,
        subagents: Vec::new(),
        waiting_on: Vec::new(),
        services: Vec::new(),
        parent: None,
    }
}

fn view() -> LiveView {
    LiveView {
        version: 1,
        generated_at: 0,
        targets: vec![target(5), target(6)],
        omitted: 0,
    }
}

fn map(focused: Option<i32>) -> Arc<Map> {
    Arc::new(Map {
        sampled: Instant::now() + Duration::from_secs(1),
        routes: HashMap::new(),
        focused: focused.map(Location::Tty),
        herdr: HashMap::new(),
    })
}

fn harnessed() -> Harnessed {
    let (link, _handles) = remote::start(Vec::new());
    let (focused_tx, focused) = watch::channel(None);
    let (maps_tx, _maps) = watch::channel(map(None));
    let (desktop_tx, desktop) = watch::channel(Some(Wm::Hyprland));
    let (done_tx, done) = mpsc::unbounded_channel();
    let (verified_tx, _verified) = mpsc::unbounded_channel();
    let nav = Nav::new(focused_tx, maps_tx, desktop, link, (done_tx, verified_tx));
    Harnessed {
        nav,
        done,
        focused,
        _desktop: desktop_tx,
    }
}

fn focus_five(nav: &mut Nav, view: &LiveView) -> oneshot::Receiver<String> {
    let (reply, answer) = oneshot::channel();
    nav.on_command(
        Command::Navigate(Verb::Focus("5:1".into())),
        reply,
        Instant::now(),
        view,
    );
    answer
}

#[tokio::test]
async fn should_select_the_session_at_the_focused_location_when_no_focus_is_in_flight() {
    let mut h = harnessed();
    h.nav.on_map(map(Some(6)), &view());
    assert_eq!(h.nav.selected(), Some(key(6)));
    assert_eq!(*h.focused.borrow(), Some(key(6)));
}

#[tokio::test]
async fn should_keep_the_selection_when_a_map_arrives_during_an_in_flight_focus() {
    let mut h = harnessed();
    let view = view();
    let _answer = focus_five(&mut h.nav, &view);
    assert_eq!(h.nav.in_flight(), 1);
    h.nav.on_map(map(Some(6)), &view);
    assert_eq!(h.nav.selected(), Some(key(5)));
}

#[tokio::test]
async fn should_follow_the_map_again_when_the_in_flight_focus_has_completed() {
    let mut h = harnessed();
    let view = view();
    let answer = focus_five(&mut h.nav, &view);
    let done = h.done.recv().await.unwrap();
    h.nav.on_done(done, None);
    assert_eq!(h.nav.in_flight(), 0);
    assert_eq!(
        answer.await.unwrap(),
        "error: terminal/window route unavailable\n"
    );
    tokio::time::sleep(Duration::from_millis(5)).await;
    h.nav.on_map(map(Some(6)), &view);
    assert_eq!(h.nav.selected(), Some(key(6)));
}

#[tokio::test]
async fn should_answer_unavailable_when_no_session_matches_the_focus_selector() {
    let mut h = harnessed();
    let (reply, answer) = oneshot::channel();
    let command = Command::Navigate(Verb::Focus("99:1".into()));
    h.nav.on_command(command, reply, Instant::now(), &view());
    assert_eq!(
        answer.await.unwrap(),
        "error: target unavailable or unknown command\n"
    );
    assert_eq!(h.nav.in_flight(), 0);
}

#[tokio::test]
async fn should_cycle_only_to_permission_rows_when_attention_mode_is_on() {
    let mut h = harnessed();
    let mut view = view();
    view.targets[1].status = Status::Permission;
    let (reply, answer) = oneshot::channel();
    h.nav.on_command(
        Command::Mode {
            attention_only: true,
        },
        reply,
        Instant::now(),
        &view,
    );
    assert_eq!(answer.await.unwrap(), "ok\n");
    let (reply, _answer) = oneshot::channel();
    h.nav
        .on_command(Command::Navigate(Verb::Next), reply, Instant::now(), &view);
    assert_eq!(h.nav.selected(), Some(key(6)));
}
