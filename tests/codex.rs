#![cfg(feature = "history")]
mod common;

use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use switchboard::model::status::Status;
use switchboard::{
    Harness,
    codex::{self, Observation, Observer},
    model::events::{Action, Event, EventKind},
    model::live::{LiveView, Target},
    process::ProcessKey,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, watch},
};

const THREAD: &str = "01890f00-0000-7000-8000-000000000001";
const NOW: i64 = 1_800_000_000_000;

fn fixture(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn completed() -> Value {
    fixture(include_str!("fixtures/codex/turn-completed.json"))
}
fn interrupted() -> Value {
    fixture(include_str!("fixtures/codex/turn-interrupted.json"))
}
fn limited() -> Value {
    fixture(include_str!("fixtures/codex/turn-failed-usage-limit.json"))
}
fn network() -> Value {
    fixture(include_str!("fixtures/codex/turn-failed-network.json"))
}
fn tokens() -> Value {
    fixture(include_str!("fixtures/codex/token-usage.json"))
}

fn key() -> ProcessKey {
    ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 1,
    }
}

fn root(harness: Harness, session: Option<&str>) -> Target {
    Target {
        key: key().into(),
        location: Some(switchboard::model::location::Location::Tty(1)),
        title: String::new(),
        project: String::new(),
        session: session.map(str::to_owned),
        observed_at: 0,
        status: Status::Working,
        suspended: false,
        status_since: 0,
        harness,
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

fn codex_root() -> Vec<Target> {
    vec![root(Harness::Codex, Some(THREAD))]
}

#[test]
fn should_end_the_turn_when_the_server_reports_it_completed() {
    let seen = codex::notification(&completed(), NOW);
    assert_eq!(
        seen,
        vec![Observation::TurnEnd {
            thread: THREAD.into(),
            turn: "01890f00-0000-7000-8000-000000000010".into(),
            at: 1_700_000_020_000
        }]
    );
}

#[test]
fn should_end_the_turn_when_the_server_reports_it_interrupted() {
    assert!(matches!(
        codex::notification(&interrupted(), NOW)[..],
        [Observation::TurnEnd { .. }]
    ));
}

#[test]
fn should_flag_a_usage_limit_when_the_error_names_it() {
    let seen = codex::notification(&limited(), NOW);
    assert!(matches!(
        seen[..],
        [Observation::TurnFailed { limit: true, .. }]
    ));
}

#[test]
fn should_flag_a_plain_failure_when_the_error_is_a_network_tag() {
    let seen = codex::notification(&network(), NOW);
    assert!(matches!(
        seen[..],
        [Observation::TurnFailed { limit: false, .. }]
    ));
}

#[test]
fn should_ignore_the_turn_when_it_is_still_in_progress() {
    let message = fixture(include_str!("fixtures/codex/turn-in-progress.json"));
    assert!(codex::notification(&message, NOW).is_empty());
}

#[test]
fn should_not_date_a_turn_in_the_future_when_the_clock_is_behind() {
    let seen = codex::notification(&completed(), 1_600_000_000_000);
    let [Observation::TurnEnd { at, .. }] = seen[..] else {
        panic!()
    };
    assert_eq!(at, 1_600_000_000_000);
}

#[test]
fn should_use_the_observation_time_when_the_turn_has_no_completion_time() {
    let mut message = completed();
    message["params"]["turn"]
        .as_object_mut()
        .unwrap()
        .remove("completedAt");
    let [Observation::TurnEnd { at, .. }] = codex::notification(&message, NOW)[..] else {
        panic!()
    };
    assert_eq!(at, NOW);
}

#[test]
fn should_split_cached_tokens_when_usage_updates() {
    let seen = codex::notification(&tokens(), NOW);
    let [Observation::Tokens { tokens, total, .. }] = seen[..] else {
        panic!()
    };
    assert_eq!(tokens, [30, 20, 60, 10]);
    assert_eq!(total, 1200);
}

#[test]
fn should_read_nothing_when_a_notification_is_malformed() {
    let mut cases = vec![
        json!({}),
        json!({"method": "turn/completed"}),
        json!({"method": "turn/completed", "params": {"threadId": 5, "turn": {}}}),
        json!({"method": "turn/completed", "params": {"threadId": "", "turn": {"id": "t", "status": "completed"}}}),
        json!({"method": "turn/completed", "params": {"threadId": "t", "turn": {"id": 3, "status": "completed"}}}),
        json!({"method": "turn/completed", "params": {"threadId": "t", "turn": {"id": "t", "status": 7}}}),
        json!({"method": "turn/completed", "params": {"threadId": "t", "turn": {"id": "t", "status": "mystery"}}}),
        json!({"method": "turn/completed", "params": {"threadId": "x".repeat(300), "turn": {"id": "t", "status": "completed"}}}),
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "t", "turnId": "u"}}),
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "t", "turnId": "u", "tokenUsage": {"last": {}, "total": {"totalTokens": 1}}}}),
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "t", "turnId": "u", "tokenUsage": {"last": {"inputTokens": -1}, "total": {"totalTokens": 1}}}}),
        json!({"method": "thread/status/changed", "params": {"threadId": "t"}}),
        json!([1, 2]),
        json!("turn/completed"),
        Value::Null,
    ];
    let mut huge = tokens();
    huge["params"]["tokenUsage"]["total"]["totalTokens"] = json!("many");
    cases.push(huge);
    for case in cases {
        assert!(codex::notification(&case, NOW).is_empty(), "{case}");
    }
}

#[test]
fn should_clamp_tokens_when_cached_exceeds_input() {
    let mut message = tokens();
    message["params"]["tokenUsage"]["last"]["cachedInputTokens"] = json!(500);
    let [Observation::Tokens { tokens, .. }] = codex::notification(&message, NOW)[..] else {
        panic!()
    };
    assert_eq!(tokens[0], 0);
}

#[test]
fn should_read_only_the_newest_turn_when_a_list_response_arrives() {
    let response = fixture(include_str!("fixtures/codex/turns-list-limit.json"));
    let seen = codex::turns_result(THREAD, &response["result"], NOW);
    assert!(matches!(
        seen[..],
        [Observation::TurnFailed { limit: true, .. }]
    ));
    assert!(codex::turns_result(THREAD, &json!({"data": []}), NOW).is_empty());
    assert!(codex::turns_result(THREAD, &json!({"data": "no"}), NOW).is_empty());
    assert!(codex::turns_result(THREAD, &Value::Null, NOW).is_empty());
}

fn hook_action(event: &Event) -> Action {
    match &event.kind {
        EventKind::Hook(h) => h.action.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn should_map_observations_to_hooks_when_the_thread_is_a_codex_root() {
    let mut observer = Observer::default();
    for (message, action) in [
        (completed(), Action::RunEnd),
        (interrupted(), Action::RunEnd),
        (limited(), Action::RunLimited),
        (network(), Action::RunFailed),
    ] {
        let events = observer.events(codex::notification(&message, NOW), &codex_root());
        assert_eq!(events.len(), 1);
        assert_eq!(hook_action(&events[0]), action);
        let EventKind::Hook(h) = &events[0].kind else {
            panic!()
        };
        assert_eq!(
            (h.key, h.session.as_str(), h.writer.as_str()),
            (Some(key().into()), THREAD, "")
        );
    }
}

#[test]
fn should_skip_the_thread_when_no_codex_root_owns_it() {
    let mut observer = Observer::default();
    let observed = codex::notification(&completed(), NOW);
    assert!(observer.events(observed.clone(), &[]).is_empty());
    assert!(
        observer
            .events(observed.clone(), &[root(Harness::Claude, Some(THREAD))])
            .is_empty()
    );
    assert!(
        observer
            .events(observed.clone(), &[root(Harness::Codex, None)])
            .is_empty()
    );
    assert!(
        observer
            .events(observed, &[root(Harness::Codex, Some("other"))])
            .is_empty()
    );
}

#[test]
fn should_emit_once_when_the_same_turn_is_observed_again() {
    let mut observer = Observer::default();
    let observed = codex::notification(&limited(), NOW);
    assert_eq!(observer.events(observed.clone(), &codex_root()).len(), 1);
    assert!(observer.events(observed, &codex_root()).is_empty());
}

#[test]
fn should_key_usage_by_turn_and_running_total_when_tokens_update() {
    let mut observer = Observer::default();
    let first = observer.events(codex::notification(&tokens(), NOW), &codex_root());
    let EventKind::Usage(u) = &first[0].kind else {
        panic!()
    };
    assert_eq!(u.message, "01890f00-0000-7000-8000-000000000010:1200");
    assert_eq!(
        (u.key, u.session.as_str(), u.tokens, u.cost_micros),
        (key().into(), THREAD, [30, 20, 60, 10], None)
    );
    let mut later = tokens();
    later["params"]["tokenUsage"]["total"]["totalTokens"] = json!(1500);
    let second = observer.events(codex::notification(&later, NOW), &codex_root());
    let EventKind::Usage(v) = &second[0].kind else {
        panic!()
    };
    assert_ne!(u.message, v.message);
    assert!(
        observer
            .events(codex::notification(&tokens(), NOW), &codex_root())
            .is_empty()
    );
}

fn read_reply(thread: Value) -> Value {
    json!({"id": 3, "result": {"thread": thread}})
}

#[test]
fn should_read_model_and_provider_when_thread_read_carries_them() {
    let reply = read_reply(
        json!({"id": THREAD, "model": "gpt-5.2-codex", "modelProvider": "azure", "status": {"type": "idle"}}),
    );
    let (model, provider) = codex::recovery::identity(&reply["result"]["thread"]);
    assert_eq!(
        (model.as_deref(), provider.as_str()),
        (Some("gpt-5.2-codex"), "azure")
    );
}

#[test]
fn should_default_to_openai_when_thread_read_has_no_provider_or_model() {
    let reply = read_reply(json!({"id": THREAD, "status": {"type": "idle"}}));
    let (model, provider) = codex::recovery::identity(&reply["result"]["thread"]);
    assert_eq!((model, provider.as_str()), (None, "openai"));
    let null = read_reply(json!({"id": THREAD, "model": null}));
    assert_eq!(
        codex::recovery::identity(&null["result"]["thread"]),
        (None, "openai".to_owned())
    );
}

#[test]
fn should_ignore_model_and_provider_when_thread_read_gives_unexpected_types() {
    for bad in [
        json!(7),
        json!(true),
        json!([1]),
        json!({"a": 1}),
        json!(""),
        json!("x".repeat(1000)),
    ] {
        let reply = read_reply(json!({"model": bad.clone(), "modelProvider": bad}));
        assert_eq!(
            codex::recovery::identity(&reply["result"]["thread"]),
            (None, "openai".to_owned())
        );
    }
    assert_eq!(
        codex::recovery::identity(&Value::Null),
        (None, "openai".to_owned())
    );
}

#[test]
fn should_carry_model_and_provider_on_usage_and_hooks_when_the_thread_was_read() {
    let mut observer = Observer::default();
    observer.identify(
        THREAD,
        &json!({"model": "gpt-5.2-codex", "modelProvider": "azure"}),
    );
    let events = observer.events(codex::notification(&tokens(), NOW), &codex_root());
    let EventKind::Usage(u) = &events[0].kind else {
        panic!()
    };
    assert_eq!(
        (u.model.as_str(), u.provider.as_deref()),
        ("gpt-5.2-codex", Some("azure"))
    );
    let events = observer.events(codex::notification(&completed(), NOW), &codex_root());
    let EventKind::Hook(h) = &events[0].kind else {
        panic!()
    };
    assert_eq!(
        (h.model.as_deref(), h.provider.as_deref()),
        (Some("gpt-5.2-codex"), Some("azure"))
    );
}

#[test]
fn should_leave_usage_identity_empty_when_the_thread_was_never_read() {
    let mut observer = Observer::default();
    let events = observer.events(codex::notification(&tokens(), NOW), &codex_root());
    let EventKind::Usage(u) = &events[0].kind else {
        panic!()
    };
    assert_eq!((u.model.as_str(), u.provider.as_deref()), ("", None));
}

#[test]
fn should_keep_the_known_identity_when_a_later_thread_read_is_not_an_object() {
    let mut observer = Observer::default();
    observer.identify(THREAD, &json!({"model": "m", "modelProvider": "p"}));
    observer.identify(THREAD, &Value::Null);
    let events = observer.events(codex::notification(&tokens(), NOW), &codex_root());
    let EventKind::Usage(u) = &events[0].kind else {
        panic!()
    };
    assert_eq!((u.model.as_str(), u.provider.as_deref()), ("m", Some("p")));
}

#[test]
fn should_survive_the_wire_when_a_codex_event_is_encoded() {
    let mut observer = Observer::default();
    let mut events = observer.events(codex::notification(&tokens(), NOW), &codex_root());
    events.extend(observer.events(codex::notification(&limited(), NOW), &codex_root()));
    for event in events {
        switchboard::wire::decode(&switchboard::wire::encode(&event).unwrap()).unwrap();
    }
}

#[test]
fn should_refuse_a_request_when_the_method_can_change_state() {
    for method in [
        "thread/start",
        "turn/start",
        "turn/interrupt",
        "thread/archive",
        "",
        "initialized",
    ] {
        assert!(codex::request(1, method, json!({})).is_err(), "{method}");
    }
    let line = codex::request(5, "thread/turns/list", json!({"threadId": "t"})).unwrap();
    assert_eq!(line.last(), Some(&b'\n'));
    assert_eq!(fixture(std::str::from_utf8(&line).unwrap())["id"], 5);
}

fn view_with(targets: Vec<Target>) -> watch::Receiver<Arc<LiveView>> {
    let (tx, rx) = watch::channel(Arc::new(LiveView {
        targets,
        ..LiveView::default()
    }));
    std::mem::forget(tx);
    rx
}

struct Fake {
    requests: BufReader<tokio::io::DuplexStream>,
    replies: tokio::io::DuplexStream,
}

impl Fake {
    async fn request(&mut self) -> Value {
        let mut line = String::new();
        tokio::time::timeout(Duration::from_secs(5), self.requests.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        fixture(&line)
    }

    async fn say(&mut self, text: &str) {
        self.replies
            .write_all(format!("{}\n", text.trim()).as_bytes())
            .await
            .unwrap();
    }

    async fn handshake(&mut self) {
        assert_eq!(self.request().await["method"], "initialize");
        self.say(include_str!("fixtures/codex/initialize-response.json"))
            .await;
        assert_eq!(self.request().await["method"], "initialized");
    }
}

type Done = tokio::task::JoinHandle<std::io::Result<()>>;

fn start(targets: Vec<Target>, poll: Duration) -> (Fake, mpsc::Receiver<Event>, Done) {
    let (client_write, requests) = tokio::io::duplex(1 << 16);
    let (replies, client_read) = tokio::io::duplex(1 << 21);
    let (tx, rx) = mpsc::channel(16);
    let views = view_with(targets);
    let task = tokio::spawn(async move {
        let mut observer = Observer::default();
        codex::session(client_read, client_write, &views, &tx, &mut observer, poll).await
    });
    (
        Fake {
            requests: BufReader::new(requests),
            replies,
        },
        rx,
        task,
    )
}

async fn next(rx: &mut mpsc::Receiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn should_handshake_then_stream_notifications_when_the_server_speaks() {
    let (mut fake, mut rx, task) = start(codex_root(), Duration::from_secs(3600));
    fake.handshake().await;
    // A bound root makes the interval's first tick poll at once; take that write before
    // hanging up, or the session may meet the closed pipe on a write (BrokenPipe) instead of a read.
    assert_eq!(fake.request().await["method"], "thread/turns/list");
    fake.say(&limited().to_string()).await;
    fake.say(&tokens().to_string()).await;
    assert_eq!(hook_action(&next(&mut rx).await), Action::RunLimited);
    assert!(matches!(next(&mut rx).await.kind, EventKind::Usage(_)));
    drop(fake);
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::UnexpectedEof
    );
}

#[tokio::test]
async fn should_poll_the_newest_turn_when_a_root_is_bound() {
    let (mut fake, mut rx, _task) = start(codex_root(), Duration::from_millis(20));
    fake.handshake().await;
    let list = fake.request().await;
    assert_eq!(list["method"], "thread/turns/list");
    assert_eq!(list["params"]["threadId"], THREAD);
    assert_eq!(list["params"]["limit"], 1);
    let mut reply = fixture(include_str!("fixtures/codex/turns-list-limit.json"));
    reply["id"] = list["id"].clone();
    fake.say(&reply.to_string()).await;
    assert_eq!(hook_action(&next(&mut rx).await), Action::RunLimited);
}

#[tokio::test]
async fn should_stamp_usage_with_model_and_provider_when_the_server_answers_thread_read() {
    let (mut fake, mut rx, _task) = start(codex_root(), Duration::from_secs(3600));
    fake.handshake().await;
    assert_eq!(fake.request().await["method"], "thread/turns/list");
    let read = fake.request().await;
    assert_eq!(read["method"], "thread/read");
    assert_eq!(read["params"]["threadId"], THREAD);
    assert_eq!(read["params"]["includeTurns"], false);
    let mut reply = read_reply(json!({"model": "gpt-5.2-codex", "modelProvider": "azure"}));
    reply["id"] = read["id"].clone();
    fake.say(&reply.to_string()).await;
    fake.say(&tokens().to_string()).await;
    let EventKind::Usage(u) = next(&mut rx).await.kind else {
        panic!()
    };
    assert_eq!(
        (u.model.as_str(), u.provider.as_deref()),
        ("gpt-5.2-codex", Some("azure"))
    );
}

#[tokio::test]
async fn should_only_send_read_only_methods_when_polling() {
    let (mut fake, _rx, _task) = start(codex_root(), Duration::from_millis(10));
    fake.handshake().await;
    for _ in 0..5 {
        let method = fake.request().await["method"].as_str().unwrap().to_owned();
        assert!(codex::allowed_request(&method), "{method}");
    }
}

#[tokio::test]
async fn should_not_poll_when_no_codex_root_is_bound() {
    let (mut fake, _rx, _task) = start(
        vec![
            root(Harness::Claude, Some(THREAD)),
            root(Harness::Codex, None),
        ],
        Duration::from_millis(10),
    );
    fake.handshake().await;
    let waited = tokio::time::timeout(Duration::from_millis(200), fake.request()).await;
    assert!(waited.is_err());
}

#[tokio::test]
async fn should_ignore_noise_when_lines_are_not_valid_or_ids_are_unknown() {
    let (mut fake, mut rx, _task) = start(codex_root(), Duration::from_secs(3600));
    assert_eq!(fake.request().await["method"], "initialize");
    fake.say("not json at all").await;
    fake.say("{\"method\":\"thread/started\",\"params\":{}}")
        .await;
    fake.say(include_str!("fixtures/codex/initialize-response.json"))
        .await;
    assert_eq!(fake.request().await["method"], "initialized");
    fake.say("{\"id\":99,\"result\":{\"data\":[]}}").await;
    fake.say("[1,2,3]").await;
    fake.say(&completed().to_string()).await;
    assert_eq!(hook_action(&next(&mut rx).await), Action::RunEnd);
}

#[tokio::test]
async fn should_stop_when_a_line_exceeds_the_limit() {
    let (mut fake, _rx, task) = start(codex_root(), Duration::from_secs(3600));
    fake.handshake().await;
    fake.replies
        .write_all(&vec![b'x'; 1024 * 1024 + 16])
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn should_fail_when_the_server_closes_before_answering_initialize() {
    let (mut fake, _rx, task) = start(codex_root(), Duration::from_secs(3600));
    assert_eq!(fake.request().await["method"], "initialize");
    drop(fake);
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_err());
}

#[tokio::test]
async fn should_stop_when_the_event_receiver_is_gone() {
    let (mut fake, rx, task) = start(codex_root(), Duration::from_secs(3600));
    fake.handshake().await;
    drop(rx);
    fake.say(&completed().to_string()).await;
    let result = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap();
    assert!(result.is_err());
}

fn board_with_running_codex() -> switchboard::Switchboard {
    let mut board = switchboard::Switchboard::new();
    let process = switchboard::Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Codex,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 7,
        boot: 1,
        parent: None,
    };
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
    board.apply(Event {
        at: 2,
        kind: EventKind::SessionStart {
            key: key().into(),
            session: THREAD.into(),
        },
    });
    board
}

fn run_start(at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(switchboard::model::events::Hook {
            key: Some(key().into()),
            session: THREAD.into(),
            writer: String::new(),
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
    }
}

fn status(board: &switchboard::Switchboard) -> Status {
    board.agents().next().unwrap().spans.status()
}

#[test]
fn should_show_limited_when_the_observer_sees_the_cap_after_a_run_started() {
    let mut board = board_with_running_codex();
    board.apply(run_start(1_699_999_000_000));
    assert_eq!(status(&board), Status::Working);
    let mut observer = Observer::default();
    for event in observer.events(codex::notification(&limited(), NOW), &codex_root()) {
        board.apply(event);
    }
    assert_eq!(status(&board), Status::Limited);
    board.apply(run_start(NOW + 1000));
    assert_eq!(status(&board), Status::Working);
}

#[test]
fn should_go_idle_when_the_observer_sees_an_interrupted_turn() {
    let mut board = board_with_running_codex();
    board.apply(run_start(1_699_999_000_000));
    let mut observer = Observer::default();
    for event in observer.events(codex::notification(&interrupted(), NOW), &codex_root()) {
        board.apply(event);
    }
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_keep_working_when_an_old_turn_end_arrives_after_a_newer_run_started() {
    let mut board = board_with_running_codex();
    board.apply(run_start(1_800_000_000_000));
    let mut observer = Observer::default();
    for event in observer.events(codex::notification(&completed(), NOW + 5000), &codex_root()) {
        board.apply(event);
    }
    assert_eq!(status(&board), Status::Working);
}

#[test]
fn should_count_usage_once_when_the_same_report_is_polled_and_pushed() {
    let mut reports = Vec::new();
    let mut observer = Observer::default();
    for event in observer.events(codex::notification(&tokens(), NOW), &codex_root()) {
        if let EventKind::Usage(u) = event.kind {
            reports.push((event.at, u));
        }
    }
    let mut again = Observer::default();
    for event in again.events(codex::notification(&tokens(), NOW + 10), &codex_root()) {
        if let EventKind::Usage(u) = event.kind {
            reports.push((event.at, u));
        }
    }
    assert_eq!(reports.len(), 2);
    assert_eq!(stored_usage(reports).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn should_time_out_when_the_server_never_answers_initialize() {
    let (mut fake, _rx, task) = start(codex_root(), Duration::from_secs(3600));
    assert_eq!(fake.request().await["method"], "initialize");
    let result = task.await.unwrap();
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
    drop(fake);
}

#[tokio::test]
async fn should_keep_a_partial_line_when_the_poll_tick_fires_mid_line() {
    let (mut fake, mut rx, _task) = start(codex_root(), Duration::from_millis(20));
    fake.handshake().await;
    let text = tokens().to_string();
    let (head, tail) = text.split_at(text.len() / 2);
    fake.replies.write_all(head.as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    fake.say(tail).await;
    assert!(matches!(next(&mut rx).await.kind, EventKind::Usage(_)));
}

fn stored_usage(
    reports: Vec<(i64, switchboard::model::events::Usage)>,
) -> Vec<switchboard::model::events::Usage> {
    let path = common::scratch(format!(
        "switchboard-usage-{}-{}",
        std::process::id(),
        reports.len()
    ))
    .join(format!("{:?}.sqlite", std::thread::current().id()));
    let _ = std::fs::remove_file(&path);
    let mut conn = switchboard::history::open(&path).unwrap();
    switchboard::history::write_usage(&mut conn, &reports).unwrap();
    switchboard::history::read_usage(&conn, 0, i64::MAX).unwrap()
}
