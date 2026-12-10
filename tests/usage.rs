#![cfg(feature = "history")]
mod common;

use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    history::{self, Message},
    model::events::{Action, Event, EventKind, Hook, Usage},
    process::ProcessKey,
    view::{History, Window},
};

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-usage-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn process() -> Process {
    Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn report(session: &str, message: &str, at: i64, output: u64) -> Usage {
    Usage {
        at,
        key: ProcessKey {
            pid: 42,
            starttime: 1,
            boot: 1,
        }
        .into(),
        session: session.into(),
        message: message.into(),
        child: None,
        model: "test".into(),
        provider: None,
        tokens: [10, output, 0, 0],
        cost_micros: None,
    }
}

fn usage_event(at: i64, usage: Usage) -> Event {
    Event {
        at,
        kind: EventKind::Usage(usage),
    }
}

fn store(name: &str) -> (PathBuf, rusqlite::Connection) {
    let path = temp(name).join("history.sqlite");
    let conn = history::open(&path).unwrap();
    (path, conn)
}

#[test]
fn should_keep_the_latest_revision_of_a_message_s_usage_when_it_is_reported_several_times() {
    let (_, mut conn) = store("revision");
    let mut first = report("s", "m", 10, 2);
    history::write_usage(&mut conn, &[(20, first.clone())]).unwrap();
    history::write_usage(&mut conn, &[(21, first.clone())]).unwrap();
    let held = first.key.process().unwrap();
    first.key = switchboard::model::agents::AgentKey::Process(switchboard::process::ProcessKey {
        pid: 43,
        ..held
    });
    first.tokens[1] = 5;
    history::write_usage(&mut conn, &[(22, first.clone())]).unwrap();
    first.tokens[1] = 3;
    history::write_usage(&mut conn, &[(19, first)]).unwrap();
    let rows = history::read_usage(&conn, 0, 1000).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].tokens, [10, 5, 0, 0]);
    assert_eq!(rows[0].key.process().unwrap().pid, 43);
}

#[test]
fn should_keep_the_latest_revision_when_the_writer_receives_reports_out_of_order() {
    let (path, _conn) = store("writer-order");
    let (sender, writer) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    let send = |at, usage| sender.send(Message::Usage { at, usage }).unwrap();
    send(22, report("s", "m", 10, 5));
    send(19, report("s", "m", 10, 3));
    send(20, report("s", "other", 10, 1));
    drop(sender);
    writer.join().unwrap();
    let rows = history::read_usage_file(&path, 0, 1000);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows.iter().find(|u| u.message == "m").unwrap().tokens[1], 5);
}

#[test]
fn should_keep_cost_and_large_counts_when_usage_round_trips_through_sqlite() {
    let (_, mut conn) = store("roundtrip");
    let mut full = report("s", "m", 10, 2);
    let held = full.key.process().unwrap();
    full.key = switchboard::model::agents::AgentKey::Process(switchboard::process::ProcessKey {
        boot: u128::MAX - 1,
        starttime: u64::from(u32::MAX) * 4,
        ..held
    });
    full.cost_micros = Some(1_234_567);
    history::write_usage(&mut conn, &[(10, full.clone())]).unwrap();
    assert_eq!(history::read_usage(&conn, 0, 1000).unwrap(), vec![full]);
}

#[test]
fn should_migrate_an_older_database_when_the_usage_table_is_missing() {
    let path = temp("migrate").join("history.sqlite");
    let old = rusqlite::Connection::open(&path).unwrap();
    old.execute_batch(
        "CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,
            start INTEGER NOT NULL, end INTEGER NOT NULL, PRIMARY KEY (session, id));
        PRAGMA user_version = 2;",
    )
    .unwrap();
    drop(old);
    let conn = history::open(&path).unwrap();
    assert!(history::read_usage(&conn, 0, 1000).unwrap().is_empty());
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);
}

#[tokio::test]
async fn should_not_grow_the_log_or_the_board_when_usage_events_arrive() {
    let board = Switchboard::new();
    let (events, inbox) = tokio::sync::mpsc::channel(8);
    let (views, _live) = tokio::sync::watch::channel(Default::default());
    let (queries, query_inbox) = tokio::sync::mpsc::channel(1);
    let (history, written) = std::sync::mpsc::channel();
    let task = tokio::spawn(switchboard::model::ingest::run(
        board,
        inbox,
        views,
        query_inbox,
        Default::default(),
        switchboard::history::History::detached(history),
        Default::default(),
    ));
    for i in 0..3 {
        events
            .send(usage_event(100 + i, report("s", &format!("m{i}"), 100, 1)))
            .await
            .unwrap();
    }
    let (reply, answer) = tokio::sync::oneshot::channel();
    let window = Window::utc(0, 1000).unwrap();
    queries
        .send(switchboard::model::ingest::Query::new(window, reply))
        .await
        .unwrap();
    assert!(answer.await.unwrap().usage.is_empty());
    drop(events);
    task.await.unwrap().unwrap();
    let records: Vec<_> = written.try_iter().collect();
    assert_eq!(records.len(), 3);
    assert!(records.iter().all(|r| matches!(r, Message::Usage { .. })));
}

#[test]
fn should_hold_no_usage_in_the_board_and_leave_the_agent_unchanged_when_usage_is_applied() {
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process()),
    });
    assert!(!board.apply(usage_event(5, report("s", "m", 5, 1))));
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Unknown
    );
}

fn lane_board(session: &str, at: i64) -> Switchboard {
    lane_board_as(session, at, Harness::Claude)
}

fn lane_board_as(session: &str, at: i64, harness: Harness) -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event {
        at,
        kind: EventKind::ProcessDetect(Process {
            harness,
            ..process()
        }),
    });
    board.apply(Event {
        at: at + 1,
        kind: EventKind::Hook(Hook {
            key: Some(process().process_key().into()),
            session: session.into(),
            writer: "".into(),
            correlation: None,
            action: Action::RunStart,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    });
    board
}

fn draw(board: &Switchboard, window: &Window, path: &Path) -> serde_json::Value {
    let history = History {
        version: 1,
        generated_at: window.start + 10_000,
        agents: board.agents().cloned().collect(),
        usage: history::read_usage_file(path, window.start, window.end),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    switchboard::view::envelope(history, window)
}

#[test]
fn should_return_a_window_s_usage_from_sqlite_in_the_timeline() {
    let window = Window::utc(1_000_000, 2_000_000).unwrap();
    let (path, mut conn) = store("timeline");
    history::write_usage(
        &mut conn,
        &[
            (1, report("s", "in", 1_500_000, 7)),
            (1, report("s", "before", 999_999, 100)),
            (1, report("s", "after", 2_000_000, 100)),
        ],
    )
    .unwrap();
    let data = draw(&lane_board("s", window.start), &window, &path);
    assert_eq!(data["totals"]["tok_in"], 10);
    assert_eq!(data["totals"]["tok_out"], 7);
    let models = &data["detail"]["sessions"]["s"]["usage"];
    assert_eq!(models.as_array().unwrap().len(), 1);
    assert_eq!(models[0]["tokens"]["output"], 7);
}

#[test]
fn should_report_no_usage_when_the_history_database_does_not_exist() {
    let window = Window::utc(1_000_000, 2_000_000).unwrap();
    let path = temp("absent").join("history.sqlite");
    let data = draw(&lane_board("s", window.start), &window, &path);
    assert_eq!(data["totals"]["tok_in"], 0);
    assert!(data["totals"]["cost_usd"].is_null());
}

#[test]
fn should_not_drop_the_writer_s_records_when_usage_and_children_arrive_together() {
    let (path, _conn) = store("mixed");
    let (sender, writer) = history::spawn(path.clone(), Duration::from_millis(10)).unwrap();
    sender
        .send(Message::Closed(vec![switchboard::children::Closed {
            session: "s".into(),
            id: "c".into(),
            label: "a".into(),
            start: 1,
            end: 2,
            suspect: false,
            kind: switchboard::model::events::ChildKind::Plain,
        }]))
        .unwrap();
    sender
        .send(Message::Usage {
            at: 3,
            usage: report("s", "m", 3, 1),
        })
        .unwrap();
    drop(sender);
    writer.join().unwrap();
    let conn = history::open(&path).unwrap();
    assert_eq!(history::read(&conn, 0, 100).unwrap().len(), 1);
    assert_eq!(history::read_usage(&conn, 0, 100).unwrap().len(), 1);
}

#[test]
fn should_read_back_a_reported_agent_s_key_when_its_usage_round_trips_through_sqlite() {
    let (_, mut conn) = store("reported-key");
    let mut reported = report("s", "m", 10, 2);
    reported.key = switchboard::model::agents::AgentKey::Reported {
        serial: 1_800_000_000_000,
    };
    history::write_usage(&mut conn, &[(10, reported.clone())]).unwrap();
    assert_eq!(history::read_usage(&conn, 0, 1000).unwrap(), vec![reported]);
}

fn priced(window: &Window, harness: Option<Harness>, usage: Vec<Usage>) -> serde_json::Value {
    let prices = switchboard::pricing::Catalog::parse(
        &serde_json::json!({"data": [{"id": "anthropic/claude-opus-5.5", "pricing": {"prompt": "0.000004", "completion": "0.00002"}}]}),
        77,
    )
    .unwrap();
    let agents = match harness {
        Some(harness) => lane_board_as("s", window.start, harness)
            .agents()
            .cloned()
            .collect(),
        None => Vec::new(),
    };
    let history = History {
        version: 1,
        generated_at: window.start + 10_000,
        agents,
        usage,
        activity: Vec::new(),
        focus: Vec::new(),
    };
    switchboard::view::envelope_priced(
        history,
        window,
        &Default::default(),
        Some(&prices),
        &Default::default(),
        &[],
    )
}

fn opus(message: &str, at: i64, output: u64) -> Usage {
    Usage {
        model: "claude-opus-5-5".into(),
        ..report("s", message, at, output)
    }
}

fn window() -> Window {
    Window::utc(1_000_000, 2_000_000).unwrap()
}

#[test]
fn should_count_claude_code_usage_as_plan_usage_at_list_price_and_bill_nothing() {
    let data = priced(
        &window(),
        Some(Harness::Claude),
        vec![opus("a", 1_500_000, 100_000), opus("b", 1_500_001, 50_000)],
    );
    // 20 input tokens at $4/M plus 150k output at $20/M
    assert_eq!(data["totals"]["plan_usd"], 3.00008);
    assert_eq!(data["totals"]["spend_usd"], 0.0);
    assert!(data["totals"]["cost_usd"].is_null());
    assert_eq!(data["totals"]["prices_fetched_at"], 77);
    let report = &data["detail"]["sessions"]["s"]["usage"][0];
    assert_eq!(report["estimated_usd"], 3.00008);
    assert_eq!(report["route"], "plan");
}

#[test]
fn should_count_codex_usage_as_plan_usage() {
    let data = priced(
        &window(),
        Some(Harness::Codex),
        vec![opus("a", 1_500_000, 50_000)],
    );
    assert_eq!(data["totals"]["plan_usd"], 1.00004);
    assert_eq!(data["totals"]["spend_usd"], 0.0);
}

#[test]
fn should_bill_pi_usage_at_the_cost_pi_reported() {
    let reported = Usage {
        cost_micros: Some(1_234),
        ..opus("a", 1_500_000, 100_000)
    };
    let data = priced(&window(), Some(Harness::Pi), vec![reported]);
    assert_eq!(data["totals"]["spend_usd"], 0.001234);
    assert_eq!(data["totals"]["plan_usd"], 0.0);
    assert_eq!(data["totals"]["cost_usd"], 0.001234);
    assert_eq!(
        data["detail"]["sessions"]["s"]["usage"][0]["route"],
        "metered"
    );
}

#[test]
fn should_bill_pi_usage_at_list_price_when_pi_reported_no_cost() {
    let data = priced(
        &window(),
        Some(Harness::Pi),
        vec![opus("a", 1_500_000, 50_000)],
    );
    assert_eq!(data["totals"]["spend_usd"], 1.00004);
    assert_eq!(data["totals"]["plan_usd"], 0.0);
}

#[test]
fn should_route_by_reported_cost_when_the_session_has_no_known_agent() {
    let reported = Usage {
        session: "gone".into(),
        cost_micros: Some(500),
        ..opus("a", 1_500_000, 10)
    };
    let silent = Usage {
        session: "gone2".into(),
        ..opus("b", 1_500_000, 50_000)
    };
    let data = priced(&window(), None, vec![reported, silent]);
    assert_eq!(data["totals"]["spend_usd"], 0.0005);
    assert_eq!(data["totals"]["plan_usd"], 1.00004);
}

#[test]
fn should_name_unpriced_models_per_route_and_sum_the_rest() {
    let data = priced(
        &window(),
        Some(Harness::Claude),
        vec![opus("a", 1_500_000, 50_000), report("s", "b", 1_500_001, 7)],
    );
    assert_eq!(data["totals"]["plan_usd"], 1.00004);
    assert_eq!(
        data["totals"]["unpriced_models"],
        serde_json::json!({"plan": ["test"], "metered": []})
    );
    let models = data["detail"]["sessions"]["s"]["usage"].as_array().unwrap();
    let unpriced = models.iter().find(|m| m["model"] == "test").unwrap();
    assert!(unpriced["estimated_usd"].is_null());
}

#[test]
fn should_leave_a_route_empty_when_none_of_its_usage_has_a_price() {
    let window = window();
    let (path, mut conn) = store("unpriced");
    history::write_usage(&mut conn, &[(1, report("s", "in", 1_500_000, 7))]).unwrap();
    let data = draw(&lane_board("s", window.start), &window, &path);
    assert!(data["totals"]["plan_usd"].is_null());
    assert_eq!(data["totals"]["spend_usd"], 0.0);
    assert!(data["totals"]["prices_fetched_at"].is_null());
    assert_eq!(
        data["totals"]["unpriced_models"]["plan"],
        serde_json::json!(["test"])
    );
}

#[test]
fn should_give_each_session_its_share_of_a_plan_limit_and_list_the_latest_limits() {
    let window = window();
    let plan = |at: i64, percent: f64| switchboard::plan::Sample {
        provider: "claude".into(),
        limit: "weekly_all".into(),
        label: "Weekly".into(),
        model: None,
        at,
        percent,
        resets_at: Some(9),
    };
    let samples = [plan(1_400_000, 50.0), plan(1_600_000, 52.0)];
    let history = History {
        version: 1,
        generated_at: window.start + 10_000,
        agents: lane_board("s", window.start).agents().cloned().collect(),
        usage: vec![opus("a", 1_500_000, 50_000)],
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let data = switchboard::view::envelope_priced(
        history,
        &window,
        &Default::default(),
        None,
        &Default::default(),
        &samples,
    );
    assert!(data["detail"]["sessions"]["s"]["plan_share"].is_null());
    assert_eq!(
        data["totals"]["plan"]["unattributed"]["claude:weekly_all"],
        2.0
    );
    let prices = switchboard::pricing::Catalog::parse(
        &serde_json::json!({"data": [{"id": "anthropic/claude-opus-5.5", "pricing": {"prompt": "0.000004", "completion": "0.00002"}}]}), 1).unwrap();
    let history = History {
        version: 1,
        generated_at: window.start + 10_000,
        agents: lane_board("s", window.start).agents().cloned().collect(),
        usage: vec![opus("a", 1_500_000, 50_000)],
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let data = switchboard::view::envelope_priced(
        history,
        &window,
        &Default::default(),
        Some(&prices),
        &Default::default(),
        &samples,
    );
    assert_eq!(
        data["detail"]["sessions"]["s"]["plan_share"]["claude:weekly_all"],
        2.0
    );
    let limits = &data["totals"]["plan"]["limits"];
    assert_eq!(limits.as_array().unwrap().len(), 1);
    assert_eq!(limits[0]["percent"], 52.0);
    assert_eq!(limits[0]["label"], "Weekly");
}
