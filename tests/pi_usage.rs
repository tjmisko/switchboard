#![cfg(feature = "history")]
mod common;

use serde_json::{Value, json};
use switchboard::model::status::Status;
use switchboard::{
    Harness, Switchboard, hook,
    model::events::{Event, EventKind},
    process::{Process, ProcessKey},
    wire,
};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/pi/usage-hook.json")).unwrap()
}

fn key() -> ProcessKey {
    ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 1,
    }
}

fn usage_of(
    payload: &Value,
    key: Option<ProcessKey>,
    at: i64,
) -> Option<switchboard::model::events::Usage> {
    match hook::parse(payload, "Usage", key, at)?.kind {
        EventKind::Usage(u) => Some(u),
        _ => None,
    }
}

#[test]
fn should_keep_token_counts_and_cost_when_pi_reports_usage() {
    let u = usage_of(&fixture(), Some(key()), 100).unwrap();
    assert_eq!(u.session, "019aaaaa-0000-7000-8000-000000000001");
    assert_eq!(u.message, "gen-1762300000-abcdefghijklmnop");
    assert_eq!(u.model, "deepseek/deepseek-v4.1-flash");
    assert_eq!(u.tokens, [1200, 340, 800, 50]);
    assert_eq!(u.cost_micros, Some(1234));
}

#[test]
fn should_drop_usage_when_the_process_is_unknown() {
    assert!(usage_of(&fixture(), None, 100).is_none());
}

#[test]
fn should_drop_usage_when_the_message_id_is_missing_or_invalid() {
    let mut payload = fixture();
    payload["message_id"] = json!("");
    assert!(usage_of(&payload, Some(key()), 1).is_none());
    payload["message_id"] = json!("x".repeat(257));
    assert!(usage_of(&payload, Some(key()), 1).is_none());
    payload["message_id"] = json!(5);
    assert!(usage_of(&payload, Some(key()), 1).is_none());
    payload.as_object_mut().unwrap().remove("message_id");
    assert!(usage_of(&payload, Some(key()), 1).is_none());
}

#[test]
fn should_default_counts_to_zero_when_fields_are_malformed() {
    let payload = json!({"session_id":"s","message_id":"m","input_tokens":"many","output_tokens":-3,"cost_total":-1.0});
    let u = usage_of(&payload, Some(key()), 1).unwrap();
    assert_eq!(u.tokens, [0, 0, 0, 0]);
    assert_eq!(u.model, "");
    assert_eq!(u.cost_micros, None);
}

#[test]
fn should_survive_the_wire_when_usage_is_encoded() {
    let record = hook::parse(&fixture(), "Usage", Some(key()), 100).unwrap();
    let bytes = wire::encode(&record).unwrap();
    let EventKind::Usage(u) = wire::decode(&bytes).unwrap().kind else {
        panic!()
    };
    assert_eq!(u.tokens, [1200, 340, 800, 50]);
    assert!(!String::from_utf8_lossy(&bytes).contains("/home/user"));
}

#[test]
fn should_count_one_report_when_the_same_message_arrives_twice() {
    let mut reports = Vec::new();
    for at in [100, 200] {
        reports.push((at, usage_of(&fixture(), Some(key()), at).unwrap()));
    }
    assert_eq!(stored_usage(reports.clone()).len(), 1);
    let mut next = fixture();
    next["message_id"] = json!("gen-second");
    reports.push((300, usage_of(&next, Some(key()), 300).unwrap()));
    assert_eq!(stored_usage(reports).len(), 2);
}

#[test]
fn should_keep_the_agent_unchanged_when_only_usage_arrives() {
    let mut board = Switchboard::new();
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Pi,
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
    assert!(!board.apply(hook::parse(&fixture(), "Usage", Some(key()), 100).unwrap()));
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Unknown
    );
}

#[cfg_attr(
    windows,
    ignore = "WINDOWS-TODO(W2): ipc::datagram_pair is unsupported"
)]
#[tokio::test]
async fn should_forward_usage_when_the_collector_receives_it() {
    let (tx, rx) = switchboard::ipc::datagram_pair().unwrap();
    let (events, mut inbox) = tokio::sync::mpsc::channel(4);
    tokio::spawn(switchboard::collector::run(
        rx,
        events,
        tokio::sync::mpsc::channel(16).0,
    ));
    let record = hook::parse(&fixture(), "Usage", Some(key()), 100).unwrap();
    tx.send(&wire::encode(&record).unwrap()).await.unwrap();
    let event = tokio::time::timeout(std::time::Duration::from_secs(2), inbox.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event.kind, EventKind::Usage(_)));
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

#[test]
fn should_carry_the_provider_when_pi_usage_names_it() {
    let mut payload = fixture();
    payload["provider"] = json!("openrouter");
    let u = usage_of(&payload, Some(key()), 100).unwrap();
    assert_eq!(u.provider.as_deref(), Some("openrouter"));
    payload["provider"] = json!("");
    assert_eq!(usage_of(&payload, Some(key()), 100).unwrap().provider, None);
}

#[test]
fn should_name_the_child_when_a_usage_payload_carries_an_agent_id() {
    let mut payload = fixture();
    assert_eq!(usage_of(&payload, Some(key()), 100).unwrap().child, None);
    payload["agent_id"] = json!("call#0");
    assert_eq!(
        usage_of(&payload, Some(key()), 100)
            .unwrap()
            .child
            .as_deref(),
        Some("call#0")
    );
    payload["agent_id"] = json!("");
    assert_eq!(usage_of(&payload, Some(key()), 100).unwrap().child, None);
}
