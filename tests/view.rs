use switchboard::{
    Harness, Process, Switchboard,
    events::{Action, Event, EventKind, Hook},
    view::{History, Window, envelope},
};

#[test]
fn maintained_projection_clips_midnight_and_preserves_open_tails() {
    let mut board = Switchboard::new();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: procfs::process::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    };
    let key = p.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    let event = |at, action| Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key),
            session: "s".into(),
            writer: "".into(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
        }),
    };
    board.apply(event(10, Action::RunStart));
    board.apply(event(20, Action::RunEnd));
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    let spans = &board.agents().next().unwrap().spans;
    assert_eq!(spans.settled.len(), 2);
    assert_eq!(spans.hot.len(), 1);
    let window = Window {
        day: "test".into(),
        start: 15,
        end: 30,
    };
    let data = envelope(
        History {
            version: 1,
            generated_at: 20,
            agents: board.agents().cloned().collect(),
            usage: Vec::new(),
            activity: Vec::new(),
            focus: Vec::new(),
        },
        &window,
    );
    assert_eq!(data["lanes"][0]["start"], 0);
    assert_eq!(
        data["lanes"][0]["segments"],
        serde_json::json!([[5, 1], [null, 2]])
    );
    assert_eq!(data["summary"]["by_status"]["1"], 5);
    assert!(data["totals"]["cost_usd"].is_null());
}

#[test]
fn local_windows_reject_bad_dates() {
    assert!(Window::local("2026-11-05").is_some());
    assert!(Window::local("2026-02-30").is_none());
    assert!(Window::local("2026-11-05&other=1").is_none());
}

fn window(start: i64, end: i64) -> Window {
    Window {
        day: "test".into(),
        start,
        end,
    }
}

fn suspended_lane(window: Window, early_suspend: bool) -> serde_json::Value {
    let mut board = Switchboard::new();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: procfs::process::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    };
    let key = p.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    let hook = |at, action| Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key),
            session: "s".into(),
            writer: "".into(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
        }),
    };
    let suspend = |at, suspended| Event {
        at,
        kind: EventKind::ProcessSuspend { key, suspended },
    };
    if early_suspend {
        board.apply(suspend(5, true));
        board.apply(suspend(8, false));
    }
    board.apply(hook(10, Action::RunStart));
    board.apply(suspend(20, true));
    board.apply(suspend(40, false));
    board.apply(hook(50, Action::RunEnd));
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    envelope(
        History {
            version: 1,
            generated_at: 60,
            agents: board.agents().cloned().collect(),
            usage: Vec::new(),
            activity: Vec::new(),
            focus: Vec::new(),
        },
        &window,
    )
}

#[test]
fn should_send_before_when_a_lane_opens_suspended_in_the_window() {
    let data = suspended_lane(window(30, 45), false);
    assert_eq!(
        data["lanes"][0]["segments"],
        serde_json::json!([[10, 5], [5, 1]])
    );
    assert_eq!(data["lanes"][0]["before"], 1);
}

#[test]
fn should_omit_before_when_the_lane_does_not_open_suspended() {
    let data = suspended_lane(window(5, 45), false);
    assert!(data["lanes"][0].get("before").is_none());
}

#[test]
fn should_omit_before_when_suspension_follows_unknown_status() {
    let data = suspended_lane(window(6, 45), true);
    assert!(data["lanes"][0].get("before").is_none());
    assert_eq!(data["lanes"][0]["segments"][0][1], 5);
}

#[test]
fn should_count_suspended_time_under_status_5_when_before_is_sent() {
    let data = suspended_lane(window(30, 45), false);
    assert_eq!(data["summary"]["by_status"]["5"], 10);
}
