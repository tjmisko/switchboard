mod common;

use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, Event, EventKind, Hook, Usage},
    process::ProcessKey,
    view::{History, Window},
};

fn board(at: i64) -> Switchboard {
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    };
    let mut board = Switchboard::new();
    board.apply(Event {
        at,
        kind: EventKind::ProcessDetect(process.clone()),
    });
    board.apply(Event {
        at: at + 1,
        kind: EventKind::Hook(Hook {
            key: Some(process.process_key().into()),
            session: "c".into(),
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

fn usage(
    session: &str,
    message: &str,
    model: &str,
    output: u64,
    cost_micros: Option<u64>,
) -> Usage {
    Usage {
        at: 1_500_000,
        key: ProcessKey {
            pid: if session.starts_with("gone") { 99 } else { 42 },
            starttime: 1,
            boot: 1,
        }
        .into(),
        session: session.into(),
        message: message.into(),
        child: None,
        model: model.into(),
        tokens: [10, output, 0, 0],
        cost_micros,
        provider: None,
    }
}

#[test]
fn should_keep_the_dashboard_cost_figures_when_a_mixed_history_is_priced() {
    let prices = switchboard::pricing::Catalog::parse(
        &serde_json::json!({"data": [{"id": "anthropic/claude-opus-5.5", "pricing": {"prompt": "0.000004", "completion": "0.00002"}}]}),
        77,
    )
    .unwrap();
    let window = Window::utc(1_000_000, 2_000_000).unwrap();
    let history = History {
        version: 1,
        generated_at: window.start + 10_000,
        agents: board(window.start).agents().cloned().collect(),
        usage: vec![
            usage("c", "a", "claude-opus-5-5", 100_000, None),
            usage("c", "b", "mystery", 7, None),
            usage("gone", "a", "claude-opus-5-5", 10, Some(500)),
            usage("gone2", "a", "claude-opus-5-5", 50_000, None),
        ],
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let data = switchboard::view::envelope_priced(
        history,
        &window,
        &Default::default(),
        Some(&prices),
        &Default::default(),
        &[],
    );
    assert_eq!(data["totals"]["plan_usd"], 3.00008);
    assert_eq!(data["totals"]["spend_usd"], 0.0005);
    assert!(data["totals"]["cost_usd"].is_null());
    assert_eq!(data["totals"]["prices_fetched_at"], 77);
    assert_eq!(
        data["totals"]["unpriced_models"],
        serde_json::json!({"plan": ["mystery"], "metered": []})
    );
    let sessions = &data["detail"]["sessions"];
    let find = |session: &str, model: &str| {
        sessions[session]["usage"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["model"] == model)
            .unwrap()
            .clone()
    };
    assert_eq!(find("c", "claude-opus-5-5")["estimated_usd"], 2.00004);
    assert_eq!(find("c", "claude-opus-5-5")["route"], "plan");
    assert!(find("c", "mystery")["estimated_usd"].is_null());
}
