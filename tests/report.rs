#![cfg(feature = "history")]
// Helpers for the Linux-only renamed-process tests are unused elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
mod common;

use serde_json::{Value, json};
use switchboard::model::status::Status;
use switchboard::{
    Event,
    model::events::{Action, EventKind, Provided},
    report, wire,
};

const NOW: i64 = 1_730_900_000_000;

fn send(value: Value) -> Result<Event, &'static str> {
    report::parse(value.to_string().as_bytes(), NOW)
}

fn base() -> Value {
    json!({"v": 1, "source": "aider", "session_id": "abc", "event": "RunStart"})
}

fn with(field: &str, value: Value) -> Value {
    let mut out = base();
    out[field] = value;
    out
}

fn provided(event: Event) -> Provided {
    let EventKind::Provided(p) = event.kind else {
        panic!("not provided");
    };
    p
}

#[test]
fn should_parse_a_minimal_run_start_when_v_source_session_id_and_event_are_present() {
    let p = provided(send(base()).unwrap());
    assert_eq!(p.session, "aider:abc");
    assert_eq!(p.source.as_str(), "aider");
    assert_eq!(p.action, Some(Action::RunStart));
    assert!(p.process.is_none() && p.claim.is_none());
}

#[test]
fn should_map_heartbeat_to_no_action_when_event_is_heartbeat() {
    let p = provided(send(with("event", json!("Heartbeat"))).unwrap());
    assert_eq!(p.action, None);
}

#[test]
fn should_map_interrupt_to_run_end_and_denial_to_attention_clear_when_reported() {
    let action = |event: &str| provided(send(with("event", json!(event))).unwrap()).action;
    assert_eq!(action("RunInterrupted"), Some(Action::RunEnd));
    assert_eq!(action("ApprovalDenied"), Some(Action::AttentionClear));
}

#[test]
fn should_reject_datagram_when_v_is_2_missing_a_string_or_a_float() {
    for v in [
        json!(2),
        json!("1"),
        json!(1.0),
        json!(null),
        json!(true),
        json!(-1),
    ] {
        assert!(send(with("v", v.clone())).is_err(), "{v}");
    }
    let mut missing = base();
    missing.as_object_mut().unwrap().remove("v");
    assert!(send(missing).is_err());
}

#[test]
fn should_reject_datagram_when_larger_than_the_cap_even_if_valid_json() {
    let pad = "x".repeat(report::REPORT_MAX);
    let big = with("label", json!(pad));
    assert!(send(big).is_err());
    let mut exact = base().to_string();
    exact.truncate(exact.len() - 1);
    exact.push_str(&format!(
        ",\"pad\":\"{}\"}}",
        "x".repeat(report::REPORT_MAX - exact.len() - 10)
    ));
    assert_eq!(exact.len(), report::REPORT_MAX);
    assert!(report::parse(exact.as_bytes(), NOW).is_ok());
    exact.insert(1, ' ');
    assert!(report::parse(exact.as_bytes(), NOW).is_err());
}

#[test]
fn should_reject_datagram_when_not_utf8_not_json_an_array_or_a_bare_string() {
    let junk: [&[u8]; 9] = [
        &[0xff, 0xfe, 0x00],
        b"",
        b"not json",
        b"[]",
        b"\"RunStart\"",
        b"null",
        b"42",
        b"{",
        b"{\"v\":1,}",
    ];
    for bytes in junk {
        assert!(report::parse(bytes, NOW).is_err(), "{bytes:?}");
    }
    let mut invalid = base().to_string().into_bytes();
    invalid.insert(10, 0xc3);
    assert!(report::parse(&invalid, NOW).is_err());
}

#[test]
fn should_reject_source_when_uppercase_empty_too_long_or_holding_forbidden_characters() {
    let long = "a".repeat(33);
    for source in [
        "Aider",
        "",
        long.as_str(),
        "a:b",
        "a/b",
        "a b",
        "a\0b",
        "claude",
        "codex",
        "pi",
        "é",
        "a.b",
        "opencode",
    ] {
        assert!(send(with("source", json!(source))).is_err(), "{source:?}");
    }
    for source in [json!(1), json!(null), json!(["aider"])] {
        assert!(send(with("source", source)).is_err());
    }
    let longest = "a".repeat(32);
    assert!(send(with("source", json!(longest))).is_ok());
    assert!(send(with("source", json!("my-agent_2"))).is_ok());
    assert!(send(with("source", json!("claude2"))).is_ok());
}

#[test]
fn should_reject_session_id_when_empty_too_long_holding_control_characters_or_not_a_string() {
    let long = "a".repeat(201);
    for id in [
        json!(""),
        json!(long),
        json!("a\nb"),
        json!("a\u{0}b"),
        json!("a\u{7f}b"),
        json!(7),
        json!(null),
    ] {
        assert!(send(with("session_id", id.clone())).is_err(), "{id}");
    }
    assert!(send(with("session_id", json!("a".repeat(200)))).is_ok());
    let mut missing = base();
    missing.as_object_mut().unwrap().remove("session_id");
    assert!(send(missing).is_err());
}

#[test]
fn should_reject_event_when_it_is_internal_unknown_or_miscased() {
    for event in [
        "PreToolUse",
        "ToolStart",
        "ToolEnd",
        "ToolFailed",
        "PermissionDenied",
        "Interrupt",
        "Usage",
        "ChildSpawn",
        "ProcessDetect",
        "ProcessDeath",
        "Rescan",
        "RunLimited",
        "Tick",
        "runstart",
        "RUNSTART",
        "",
        " RunStart",
    ] {
        assert!(send(with("event", json!(event))).is_err(), "{event:?}");
    }
    assert!(send(with("event", json!(3))).is_err());
    let mut missing = base();
    missing.as_object_mut().unwrap().remove("event");
    assert!(send(missing).is_err());
}

#[test]
fn should_accept_every_report_event_name_when_spelled_exactly() {
    for event in [
        "SessionStart",
        "RunStart",
        "RunEnd",
        "RunInterrupted",
        "RunFailed",
        "AttentionRaise",
        "AttentionClear",
        "ApprovalDenied",
        "SessionEnd",
        "Heartbeat",
    ] {
        assert!(send(with("event", json!(event))).is_ok(), "{event}");
    }
}

#[test]
fn should_ignore_unknown_fields_when_a_datagram_carries_extras() {
    let mut extra = base();
    extra["future"] = json!({"nested": [1, 2, 3]});
    extra["writer"] = json!("someone");
    extra["tool"] = json!("Bash");
    let p = provided(send(extra).unwrap());
    assert_eq!(p.session, "aider:abc");
}

#[test]
fn should_stamp_now_when_at_is_absent_negative_a_string_or_two_minutes_off() {
    assert_eq!(send(base()).unwrap().at, NOW);
    for at in [
        json!(-5),
        json!("1730900000000"),
        json!(NOW + 120_000),
        json!(NOW - 120_000),
        json!(1.5),
        json!(null),
        json!(i64::MIN),
    ] {
        assert_eq!(send(with("at", at.clone())).unwrap().at, NOW, "{at}");
    }
}

#[test]
fn should_keep_at_when_it_is_within_the_skew() {
    assert_eq!(
        send(with("at", json!(NOW - 30_000))).unwrap().at,
        NOW - 30_000
    );
    assert_eq!(
        send(with("at", json!(NOW + 60_000))).unwrap().at,
        NOW + 60_000
    );
}

#[test]
fn should_drop_cwd_when_relative_or_over_1024_bytes() {
    for cwd in [
        "relative/path",
        "",
        "./x",
        &format!("/{}", "a".repeat(1024)),
        "/a\0b",
    ] {
        let p = provided(send(with("cwd", json!(cwd))).unwrap());
        assert!(p.cwd.is_none(), "{cwd:?}");
    }
    let p = provided(send(with("cwd", json!("/abs/path"))).unwrap());
    assert_eq!(p.cwd.unwrap().to_str(), Some("/abs/path"));
    assert!(send(with("cwd", json!(5))).is_err());
}

#[test]
fn should_truncate_label_and_strip_control_characters_when_label_is_long_or_dirty() {
    let p = provided(send(with("label", json!("é".repeat(200)))).unwrap());
    assert_eq!(p.label.unwrap().chars().count(), 128);
    let p = provided(send(with("label", json!("a\nb\u{1b}[31mc"))).unwrap());
    assert_eq!(p.label.as_deref(), Some("ab[31mc"));
    for empty in [json!(""), json!("\n\t")] {
        assert!(
            provided(send(with("label", empty)).unwrap())
                .label
                .is_none()
        );
    }
    assert!(send(with("label", json!(["x"]))).is_err());
}

#[test]
fn should_reject_datagram_when_pid_is_given_without_starttime_or_the_reverse() {
    let mut pid_only = base();
    pid_only["pid"] = json!(100);
    assert!(send(pid_only).is_err());
    let mut start_only = base();
    start_only["starttime"] = json!(100);
    assert!(send(start_only).is_err());
}

#[test]
fn should_carry_the_claim_when_pid_and_starttime_are_both_given() {
    let mut both = base();
    both["pid"] = json!(100);
    both["starttime"] = json!(555);
    assert_eq!(provided(send(both).unwrap()).claim, Some((100, 555)));
}

#[test]
fn should_reject_datagram_when_pid_or_starttime_has_the_wrong_type_or_range() {
    for (pid, starttime) in [
        (json!("100"), json!(5)),
        (json!(100), json!("5")),
        (json!(100), json!(-5)),
        (json!(1.5), json!(5)),
        (json!(i64::MAX), json!(5)),
        (json!(null), json!(5)),
    ] {
        let mut bad = base();
        bad["pid"] = pid.clone();
        bad["starttime"] = starttime.clone();
        assert!(send(bad).is_err(), "{pid} {starttime}");
    }
}

#[test]
fn should_refuse_to_encode_provided_when_journaling() {
    let event = send(base()).unwrap();
    assert!(wire::encode(&event).is_err());
}

#[test]
fn should_reject_a_wire_record_when_it_arrives_as_a_report_datagram() {
    let record = wire::encode(&Event {
        at: 1,
        kind: EventKind::Tick,
    })
    .unwrap();
    assert!(report::parse(&record, NOW).is_err());
}

#[test]
fn should_accept_the_old_kind_when_a_datagram_says_provider() {
    for kind in ["session", "provider"] {
        let bytes = with("kind", json!(kind)).to_string();
        assert!(
            matches!(
                report::dispatch(bytes.as_bytes(), NOW),
                Ok(report::Datagram::Session(_))
            ),
            "{kind}"
        );
    }
}

#[test]
fn should_reject_a_datagram_when_its_kind_is_unknown_or_not_a_string() {
    for kind in [
        json!("reader"),
        json!("Provider"),
        json!(""),
        json!(1),
        Value::Null,
    ] {
        let bytes = with("kind", kind).to_string();
        assert!(report::dispatch(bytes.as_bytes(), NOW).is_err(), "{bytes}");
    }
}

use std::{sync::Arc, time::Duration};
use switchboard::{
    Harness, Process, Switchboard,
    history::Message,
    model::ingest,
    model::live::{LiveView, Target},
    view::Window,
};
use tokio::sync::{mpsc, oneshot, watch};

struct Rig {
    events: mpsc::Sender<Event>,
    queries: mpsc::Sender<ingest::Query>,
    live: watch::Receiver<Arc<LiveView>>,
    written: std::sync::mpsc::Receiver<Message>,
    now: i64,
    _task: tokio::task::JoinHandle<std::io::Result<()>>,
}

impl Rig {
    fn new(board: Switchboard) -> Rig {
        let (events, inbox) = mpsc::channel(256);
        let (views, live) = watch::channel(Default::default());
        let (queries, query_inbox) = mpsc::channel(4);
        let (history, written) = std::sync::mpsc::channel();
        let task = tokio::spawn(ingest::run(
            board,
            inbox,
            views,
            query_inbox,
            Default::default(),
            switchboard::history::History::detached(history),
            Default::default(),
        ));
        Rig {
            events,
            queries,
            live,
            written,
            now: chrono::Utc::now().timestamp_millis(),
            _task: task,
        }
    }

    async fn send(&self, value: Value) {
        let arrived = value["at"].as_i64().unwrap_or(self.now);
        self.send_arriving(value, arrived).await;
    }

    async fn send_arriving(&self, value: Value, arrived: i64) {
        let event = report::parse(value.to_string().as_bytes(), arrived).unwrap();
        self.events.send(event).await.unwrap();
    }

    async fn tick(&self, offset: i64) {
        let at = self.now + offset;
        self.events
            .send(Event {
                at,
                kind: EventKind::Tick,
            })
            .await
            .unwrap();
    }

    async fn barrier(&mut self) {
        static NEXT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1000);
        let pid = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let process = Process {
            pid,
            ppid: 1,
            tty: pid,
            harness: Harness::Claude,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        };
        self.events
            .send(Event {
                at: self.now,
                kind: EventKind::ProcessDetect(process),
            })
            .await
            .unwrap();
        tokio::time::timeout(
            Duration::from_secs(5),
            self.live.wait_for(|view| {
                view.targets
                    .iter()
                    .any(|t| t.key.process().is_some_and(|k| k.pid == pid))
            }),
        )
        .await
        .unwrap()
        .unwrap();
    }

    async fn rows(&mut self) -> Vec<Target> {
        self.barrier().await;
        self.live
            .borrow()
            .targets
            .iter()
            .filter(|t| matches!(t.harness, Harness::External(_)))
            .cloned()
            .collect()
    }

    async fn ended(&mut self) -> Vec<(String, Option<i64>)> {
        self.barrier().await;
        let (reply, answer) = oneshot::channel();
        let window = Window::utc(self.now - 1000, self.now + 600_000).unwrap();
        self.queries
            .send(ingest::Query::new(window, reply))
            .await
            .unwrap();
        let mut agents: Vec<_> = answer
            .await
            .unwrap()
            .agents
            .into_iter()
            .filter(|a| matches!(a.harness, Harness::External(_)))
            .map(|a| (a.session.unwrap_or_default(), a.ended_at))
            .collect();
        agents.sort();
        agents
    }

    fn journal(&self) -> Vec<Event> {
        self.written
            .try_iter()
            .filter_map(|record| match record {
                Message::Journal(entries) => Some(entries),
                _ => None,
            })
            .flatten()
            .map(|(_, event)| event)
            .collect()
    }
}

fn start(rig: &Rig, source: &str, id: &str, event: &str, offset: i64) -> Value {
    json!({"v": 1, "source": source, "session_id": id, "event": event, "at": rig.now + offset,
        "cwd": "/tmp/project"})
}

#[tokio::test]
async fn should_mint_one_working_row_named_for_its_source_when_run_start_arrives_for_a_new_session()
{
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].harness.name(), "aider");
    assert!(rows[0].key.reported());
    assert_eq!(rows[0].location, None);
    assert_eq!(rows[0].status, Status::Working);
    assert_eq!(rows[0].session.as_deref(), Some("aider:a"));
    assert_eq!(rows[0].project, "project");
}

#[tokio::test]
async fn should_mint_an_idle_row_when_heartbeat_arrives_for_a_new_session() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "Heartbeat", 0)).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, Status::Idle);
}

#[tokio::test]
async fn should_mint_a_row_when_session_start_or_attention_raise_arrives_for_a_new_session() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "SessionStart", 0)).await;
    rig.send(start(&rig, "aider", "b", "AttentionRaise", 0))
        .await;
    assert_eq!(rig.rows().await.len(), 2);
}

#[tokio::test]
async fn should_not_mint_when_a_late_end_or_clear_arrives_for_an_unknown_session() {
    let mut rig = Rig::new(Switchboard::new());
    for event in ["RunEnd", "AttentionClear", "RunFailed", "SessionEnd"] {
        rig.send(start(&rig, "aider", "ghost", event, 0)).await;
    }
    assert!(rig.rows().await.is_empty());
    assert!(rig.ended().await.is_empty());
}

#[tokio::test]
async fn should_mint_distinct_keys_when_two_sessions_start_in_the_same_millisecond() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "b", "RunStart", 0)).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 2);
    assert_ne!(rows[0].key, rows[1].key);
}

#[tokio::test]
async fn should_keep_sessions_apart_when_two_sources_use_the_same_session_id() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "same", "RunStart", 0)).await;
    rig.send(start(&rig, "goose", "same", "RunStart", 0)).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 2);
    let mut names: Vec<_> = rows.iter().map(|r| r.harness.name().to_string()).collect();
    names.sort();
    assert_eq!(names, ["aider", "goose"]);
}

#[tokio::test]
async fn should_go_to_permission_then_back_to_working_when_attention_raise_then_clear_arrive() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "a", "AttentionRaise", 10))
        .await;
    assert_eq!(rig.rows().await[0].status, Status::Permission);
    rig.send(start(&rig, "aider", "a", "AttentionClear", 20))
        .await;
    assert_eq!(rig.rows().await[0].status, Status::Working);
}

#[tokio::test]
async fn should_go_back_to_working_when_a_reported_approval_is_denied() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "a", "AttentionRaise", 10))
        .await;
    assert_eq!(rig.rows().await[0].status, Status::Permission);
    rig.send(start(&rig, "aider", "a", "ApprovalDenied", 20))
        .await;
    assert_eq!(rig.rows().await[0].status, Status::Working);
}

#[tokio::test]
async fn should_end_the_row_when_a_keyless_session_end_arrives_and_mint_a_fresh_row_when_the_id_starts_again()
 {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    let first = rig.rows().await[0].key;
    rig.send(start(&rig, "aider", "a", "SessionEnd", 100)).await;
    assert!(rig.rows().await.is_empty());
    assert_eq!(
        rig.ended().await,
        [("aider:a".to_string(), Some(rig.now + 100))]
    );
    rig.send(start(&rig, "aider", "a", "RunStart", 200)).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].key, first);
}

#[tokio::test]
async fn should_not_bring_a_row_back_when_a_late_run_end_follows_its_session_end() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "a", "SessionEnd", 100)).await;
    rig.send(start(&rig, "aider", "a", "RunEnd", 110)).await;
    rig.send(start(&rig, "aider", "a", "SessionEnd", 120)).await;
    assert!(rig.rows().await.is_empty());
}

#[tokio::test]
async fn should_end_the_row_at_its_last_heard_time_when_silent_past_30s_at_a_tick() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.tick(20_000).await;
    assert_eq!(rig.rows().await.len(), 1);
    rig.tick(31_000).await;
    assert!(rig.rows().await.is_empty());
    assert_eq!(rig.ended().await, [("aider:a".to_string(), Some(rig.now))]);
}

#[tokio::test]
async fn should_keep_the_row_when_a_heartbeat_at_25s_precedes_a_tick_at_40s() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "a", "Heartbeat", 25_000))
        .await;
    rig.tick(40_000).await;
    assert_eq!(rig.rows().await.len(), 1);
    rig.tick(56_000).await;
    assert!(rig.rows().await.is_empty());
    assert_eq!(rig.ended().await[0].1, Some(rig.now + 25_000));
}

#[tokio::test]
async fn should_keep_the_row_when_heartbeats_are_stamped_45s_in_the_past() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send_arriving(start(&rig, "aider", "a", "RunStart", -45_000), rig.now)
        .await;
    for beat in [10_000, 20_000, 30_000, 40_000] {
        rig.send_arriving(
            start(&rig, "aider", "a", "Heartbeat", beat - 45_000),
            rig.now + beat,
        )
        .await;
        rig.tick(beat + 5_000).await;
        assert_eq!(rig.rows().await.len(), 1, "{beat}");
    }
    assert!(rig.ended().await.iter().all(|(_, ended)| ended.is_none()));
}

#[tokio::test]
async fn should_end_the_row_when_heartbeats_are_stamped_in_the_future_but_stop_arriving() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send_arriving(start(&rig, "aider", "a", "RunStart", 50_000), rig.now)
        .await;
    rig.tick(31_000).await;
    assert!(rig.rows().await.is_empty());
}

#[tokio::test]
async fn should_keep_the_row_when_any_non_heartbeat_event_arrives_within_the_silence_window() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "a", "RunEnd", 25_000)).await;
    rig.tick(40_000).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, Status::Idle);
}

fn bound(pid: i32, source: &str) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 0,
        harness: Harness::from_name(source).unwrap(),
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 77,
        boot: 1,
        parent: None,
    }
}

#[tokio::test]
async fn should_not_end_a_pid_bound_row_by_the_stale_cap_when_it_is_silent() {
    let mut rig = Rig::new(Switchboard::new());
    let event = report::parse(
        start(&rig, "aider", "a", "RunStart", 0)
            .to_string()
            .as_bytes(),
        rig.now,
    )
    .unwrap();
    let EventKind::Provided(mut p) = event.kind else {
        panic!()
    };
    p.process = Some(bound(555, "aider"));
    rig.events
        .send(Event {
            at: event.at,
            kind: EventKind::Provided(p),
        })
        .await
        .unwrap();
    rig.tick(600_000).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key.process().unwrap().pid, 555);
    assert!(!rows[0].key.reported());
}

#[tokio::test]
async fn should_only_close_the_session_when_a_pid_bound_session_end_arrives() {
    let mut rig = Rig::new(Switchboard::new());
    for (event, offset) in [("RunStart", 0), ("SessionEnd", 50)] {
        let parsed = report::parse(
            start(&rig, "aider", "a", event, offset)
                .to_string()
                .as_bytes(),
            rig.now,
        )
        .unwrap();
        let EventKind::Provided(mut p) = parsed.kind else {
            panic!()
        };
        p.process = Some(bound(555, "aider"));
        rig.events
            .send(Event {
                at: parsed.at,
                kind: EventKind::Provided(p),
            })
            .await
            .unwrap();
    }
    assert_eq!(rig.rows().await.len(), 1);
}

#[tokio::test]
async fn should_share_one_row_when_two_sessions_name_the_same_bound_pid() {
    let mut rig = Rig::new(Switchboard::new());
    for id in ["a", "b"] {
        let parsed = report::parse(
            start(&rig, "aider", id, "RunStart", 0)
                .to_string()
                .as_bytes(),
            rig.now,
        )
        .unwrap();
        let EventKind::Provided(mut p) = parsed.kind else {
            panic!()
        };
        p.process = Some(bound(555, "aider"));
        rig.events
            .send(Event {
                at: parsed.at,
                kind: EventKind::Provided(p),
            })
            .await
            .unwrap();
    }
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.as_deref(), Some("aider:b"));
}

#[tokio::test]
async fn should_refuse_the_65th_live_reported_row_when_a_sender_floods_new_sessions() {
    let mut rig = Rig::new(Switchboard::new());
    for n in 0..70 {
        rig.send(start(&rig, "flood", &format!("s{n}"), "RunStart", 0))
            .await;
    }
    assert_eq!(rig.rows().await.len(), 64);
    rig.send(start(&rig, "flood", "s0", "RunEnd", 5)).await;
    rig.send(start(&rig, "flood", "s1", "SessionEnd", 5)).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 63);
    rig.send(start(&rig, "flood", "late", "RunStart", 10)).await;
    assert_eq!(rig.rows().await.len(), 64);
}

fn local_row() -> Switchboard {
    let mut board = Switchboard::new();
    let own = switchboard::process::key_for_pid(std::process::id() as i32).unwrap();
    let process = Process {
        pid: own.pid,
        ppid: 1,
        tty: 5,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: own.starttime,
        boot: own.boot,
        parent: None,
    };
    let key = process.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
    board.apply(Event {
        at: 2,
        kind: EventKind::SessionStart {
            key: key.into(),
            session: "x".into(),
        },
    });
    board
}

#[tokio::test]
async fn should_leave_the_local_row_untouched_when_a_report_names_a_session_held_by_a_local_agent()
{
    let mut rig = Rig::new(local_row());
    rig.send(start(&rig, "aider", "x", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "x", "SessionEnd", 10)).await;
    rig.rows().await;
    let view = rig.live.borrow().clone();
    let local = view
        .targets
        .iter()
        .find(|t| {
            t.key
                .process()
                .is_some_and(|k| k.pid == std::process::id() as i32)
        })
        .unwrap();
    assert_eq!(local.session.as_deref(), Some("x"));
    assert_eq!(local.status, Status::Unknown);
}

fn replayed(events: Vec<Event>) -> Switchboard {
    let events = events
        .into_iter()
        .filter(|e| !matches!(e.kind, EventKind::Tick))
        .map(|e| wire::decode(&wire::encode(&e).unwrap()).unwrap())
        .collect();
    switchboard::journal::replay(events)
}

#[tokio::test]
async fn should_survive_journal_replay_when_events_are_written_then_replayed() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "goose", "b", "AttentionRaise", 0))
        .await;
    rig.send(start(&rig, "aider", "c", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "c", "SessionEnd", 5)).await;
    let before = rig.rows().await;
    assert_eq!(before.len(), 2);
    let board = replayed(rig.journal());
    let mut after = LiveView::new(&board, 1, rig.now);
    after
        .targets
        .retain(|t| matches!(t.harness, Harness::External(_)));
    let mut want: Vec<_> = before
        .iter()
        .map(|t| {
            (
                t.key,
                t.harness.name().to_string(),
                t.session.clone(),
                t.status,
            )
        })
        .collect();
    let mut got: Vec<_> = after
        .targets
        .iter()
        .map(|t| {
            (
                t.key,
                t.harness.name().to_string(),
                t.session.clone(),
                t.status,
            )
        })
        .collect();
    want.sort_by_key(|t| t.2.clone());
    got.sort_by_key(|t| t.2.clone());
    assert_eq!(got, want);
}

#[tokio::test]
async fn should_keep_restored_rows_live_when_startup_reconciliation_runs() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.rows().await;
    let board = replayed(rig.journal());
    let mut restarted = Rig::new(board);
    tokio::time::timeout(
        Duration::from_secs(5),
        restarted
            .live
            .wait_for(|view| view.targets.iter().any(|t| t.key.reported())),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(restarted.rows().await.len(), 1);
}

#[tokio::test]
async fn should_give_restored_rows_a_full_timeout_when_the_daemon_restarts() {
    let mut rig = Rig::new(Switchboard::new());
    rig.send(start(&rig, "aider", "a", "RunStart", 0)).await;
    rig.send(start(&rig, "aider", "b", "RunStart", 0)).await;
    rig.rows().await;
    let board = replayed(rig.journal());
    let mut restarted = Rig::new(board);
    restarted.tick(20_000).await;
    assert_eq!(restarted.rows().await.len(), 2);
    restarted
        .send(start(&restarted, "aider", "a", "Heartbeat", 25_000))
        .await;
    restarted.tick(31_000).await;
    let rows = restarted.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.as_deref(), Some("aider:a"));
}

use switchboard::{harness::Source, process};

fn spawn_sleep() -> std::process::Child {
    std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .unwrap()
}

fn aider() -> Source {
    Source::parse("aider").unwrap()
}

fn starttime(pid: i32) -> u64 {
    process::key_for_pid(pid).unwrap().starttime
}

#[test]
fn should_bind_to_a_live_child_when_pid_and_starttime_match() {
    let mut child = spawn_sleep();
    let pid = child.id() as i32;
    let p = process::bind(aider(), pid, starttime(pid), Some("/tmp".into()), &[]).unwrap();
    assert_eq!(p.process_key(), process::key_for_pid(pid).unwrap());
    assert!(!switchboard::model::agents::AgentKey::from(p.process_key()).reported());
    assert_eq!((p.tty, p.harness.name()), (0, "aider"));
    assert_eq!(p.cwd.as_deref(), Some(std::path::Path::new("/tmp")));
    let found = process::bind(aider(), pid, starttime(pid), None, &[]).unwrap();
    assert!(found.cwd.is_some());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[cfg(unix)]
#[test]
fn should_not_bind_when_starttime_mismatches_the_pid_is_dead_foreign_or_invalid() {
    let mut child = spawn_sleep();
    let pid = child.id() as i32;
    let real = starttime(pid);
    assert!(process::bind(aider(), pid, real + 1, None, &[]).is_none());
    assert!(process::bind(aider(), pid, 0, None, &[]).is_none());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(process::bind(aider(), pid, real, None, &[]).is_none());
    let foreign = common::foreign_process();
    assert!(process::bind(aider(), foreign.pid, starttime(foreign.pid), None, &[]).is_none());
    for pid in [0, -1, i32::MIN, i32::MAX] {
        assert!(process::bind(aider(), pid, 1, None, &[]).is_none(), "{pid}");
    }
}

#[test]
fn should_not_bind_when_the_process_is_a_zombie() {
    let mut child = spawn_sleep();
    let pid = child.id() as i32;
    let real = starttime(pid);
    child.kill().unwrap();
    for _ in 0..200 {
        if process::definitely_dead(process::key_for_pid(pid).unwrap()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(process::bind(aider(), pid, real, None, &[]).is_none());
    child.wait().unwrap();
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_not_bind_when_the_comm_is_a_builtin_harness() {
    let dir = common::scratch(format!("switchboard-report-comm-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake = dir.join("claude");
    std::os::unix::fs::symlink("/bin/sleep", &fake).unwrap();
    let spawned = std::process::Command::new("setsid")
        .arg(&fake)
        .arg("30")
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            panic!("{e}");
        }
    };
    let pid = child.id() as i32;
    for _ in 0..500 {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if comm.trim() == "claude" {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let real = starttime(pid);
    let bound = process::bind(aider(), pid, real, None, &[]);
    child.kill().unwrap();
    child.wait().unwrap();
    let _ = std::fs::remove_dir_all(dir);
    assert!(bound.is_none());
}

#[tokio::test]
async fn should_end_a_bound_row_when_its_process_dies() {
    let mut child = spawn_sleep();
    let pid = child.id() as i32;
    let bound = process::bind(aider(), pid, starttime(pid), None, &[]).unwrap();
    let mut rig = Rig::new(Switchboard::new());
    let parsed = report::parse(
        start(&rig, "aider", "a", "RunStart", 0)
            .to_string()
            .as_bytes(),
        rig.now,
    )
    .unwrap();
    let EventKind::Provided(mut p) = parsed.kind else {
        panic!()
    };
    p.process = Some(bound);
    rig.events
        .send(Event {
            at: parsed.at,
            kind: EventKind::Provided(p),
        })
        .await
        .unwrap();
    assert_eq!(rig.rows().await.len(), 1);
    tokio::spawn(process::poll_processes(
        rig.events.clone(),
        Vec::new(),
        rig.live.clone(),
        &[],
        tokio::sync::mpsc::channel(16).1,
    ));
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(rig.rows().await.len(), 1);
    child.kill().unwrap();
    tokio::time::timeout(
        Duration::from_secs(3),
        rig.live.wait_for(|view| {
            !view
                .targets
                .iter()
                .any(|t| t.key.process().is_some_and(|k| k.pid == pid))
        }),
    )
    .await
    .unwrap()
    .unwrap();
    child.wait().unwrap();
    assert!(rig.rows().await.is_empty());
}

fn discovered(pid: i32, source: &str) -> Process {
    Process {
        tty: 40 + pid,
        ..bound(pid, source)
    }
}

#[tokio::test]
async fn should_leave_a_discovered_custom_row_alive_when_stale_runs_ten_minutes_later() {
    let mut rig = Rig::new(Switchboard::new());
    rig.events
        .send(Event {
            at: rig.now,
            kind: EventKind::ProcessDetect(discovered(556, "aider")),
        })
        .await
        .unwrap();
    rig.tick(600_000).await;
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key.process().unwrap().pid, 556);
    assert!(rows[0].navigable());
}

fn provided_with(rig: &Rig, id: &str, process: Option<Process>) -> Event {
    let parsed = report::parse(
        start(rig, "aider", id, "RunStart", 0)
            .to_string()
            .as_bytes(),
        rig.now,
    )
    .unwrap();
    let EventKind::Provided(mut p) = parsed.kind else {
        panic!()
    };
    p.process = process;
    Event {
        at: parsed.at,
        kind: EventKind::Provided(p),
    }
}

#[tokio::test]
async fn should_join_a_discovered_custom_row_when_a_datagram_binds_its_pid() {
    let mut rig = Rig::new(Switchboard::new());
    let row = discovered(556, "aider");
    rig.events
        .send(Event {
            at: rig.now,
            kind: EventKind::ProcessDetect(row.clone()),
        })
        .await
        .unwrap();
    rig.events
        .send(provided_with(&rig, "abc", Some(row)))
        .await
        .unwrap();
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key.process().unwrap().pid, 556);
    assert_eq!(rows[0].session.as_deref(), Some("aider:abc"));
    assert!(rows[0].navigable());
    assert_eq!(rows[0].status, Status::Working);
}

#[tokio::test]
async fn should_land_a_pidless_datagram_on_the_hook_bound_row_when_the_session_is_already_held() {
    let mut rig = Rig::new(Switchboard::new());
    let row = discovered(556, "aider");
    let key = row.process_key();
    rig.events
        .send(Event {
            at: rig.now,
            kind: EventKind::ProcessDetect(row),
        })
        .await
        .unwrap();
    let hook = |action| Event {
        at: rig.now - 100,
        kind: EventKind::Hook(switchboard::model::events::Hook {
            key: Some(key.into()),
            session: "aider:abc".into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    };
    rig.events.send(hook(Action::SessionStart)).await.unwrap();
    rig.events.send(hook(Action::RunEnd)).await.unwrap();
    assert_eq!(rig.rows().await[0].status, Status::Idle);
    rig.events
        .send(provided_with(&rig, "abc", None))
        .await
        .unwrap();
    let rows = rig.rows().await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].key, key.into());
    assert_eq!(rows[0].status, Status::Working);
}

#[tokio::test]
async fn should_not_count_discovered_custom_rows_against_the_socket_row_cap() {
    let mut rig = Rig::new(Switchboard::new());
    rig.events
        .send(Event {
            at: rig.now,
            kind: EventKind::ProcessDetect(discovered(556, "aider")),
        })
        .await
        .unwrap();
    for i in 0..report::REPORT_SESSIONS {
        rig.send(start(&rig, "aider", &format!("s{i}"), "RunStart", 0))
            .await;
    }
    assert_eq!(rig.rows().await.len(), report::REPORT_SESSIONS + 1);
    rig.send(start(&rig, "aider", "over", "RunStart", 0)).await;
    assert_eq!(rig.rows().await.len(), report::REPORT_SESSIONS + 1);
}

#[tokio::test]
async fn should_not_count_tty_bound_rows_when_many_custom_processes_are_discovered() {
    let mut rig = Rig::new(Switchboard::new());
    for pid in 0..(report::REPORT_SESSIONS as i32 + 8) {
        let event = Event {
            at: rig.now,
            kind: EventKind::ProcessDetect(discovered(600 + pid, "aider")),
        };
        rig.events.send(event).await.unwrap();
    }
    rig.send(start(&rig, "aider", "socket", "RunStart", 0))
        .await;
    assert_eq!(rig.rows().await.len(), report::REPORT_SESSIONS + 9);
}

#[test]
fn should_accept_a_report_datagram_with_provider_and_model() {
    let mut value = base();
    value["provider"] = json!("openrouter");
    value["model"] = json!("deepseek/deepseek-v4.1-flash");
    value["parent"] = json!("claude:xyz");
    let p = provided(send(value).unwrap());
    assert_eq!(p.provider.as_deref(), Some("openrouter"));
    assert_eq!(p.model.as_deref(), Some("deepseek/deepseek-v4.1-flash"));
    assert_eq!(p.parent.as_deref(), Some("claude:xyz"));
}

#[test]
fn should_keep_accepting_a_report_datagram_without_them() {
    let p = provided(send(base()).unwrap());
    assert_eq!((p.provider, p.model, p.parent), (None, None, None));
}

#[test]
fn should_reject_or_trim_identity_fields_when_not_strings_or_too_long() {
    assert!(send(with("provider", json!(5))).is_err());
    assert!(send(with("model", json!(["a"]))).is_err());
    let p = provided(send(with("model", json!("m".repeat(500)))).unwrap());
    assert_eq!(p.model.unwrap().len(), 128);
    let p = provided(send(with("provider", json!(""))).unwrap());
    assert_eq!(p.provider, None);
}

#[test]
fn should_carry_provider_and_model_onto_the_hook_when_expanding_a_datagram() {
    let board = switchboard::Switchboard::new();
    let mut value = base();
    value["provider"] = json!("openrouter");
    value["model"] = json!("m");
    let p = provided(send(value).unwrap());
    let events = report::expand(&board, &mut Default::default(), p, NOW);
    let hooks: Vec<_> = events
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::Hook(h) => Some(h),
            _ => None,
        })
        .collect();
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].provider.as_deref(), Some("openrouter"));
    assert_eq!(hooks[0].model.as_deref(), Some("m"));
}
