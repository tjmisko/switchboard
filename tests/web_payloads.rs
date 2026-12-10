// The dashboard's payload types in web/types.ts are written by hand. These tests render each
// payload from the daemon's own serializers into web/fixtures/*.ts, where `satisfies` makes
// `tsc --noEmit` fail when a field is added, dropped or changes shape.

mod common;

use serde_json::{Value, json};
use switchboard::{
    children::Closed,
    model::{
        agents::AgentKey,
        events::{Focus, ToolCall, Usage},
        workflows::{Run, Worker},
    },
    process::ProcessKey,
    settled::{AgentRow, ClosedAttention, ClosedWait, RunRow},
    stored::Stored,
    view::{History, Window},
};

const WRITE: &str = "SWITCHBOARD_WRITE_FIXTURES";

fn key() -> AgentKey {
    ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 1,
    }
    .into()
}

fn window() -> Window {
    Window {
        day: "2026-11-05".into(),
        start: 100_000,
        end: 1_000_000,
    }
}

fn run(start: i64, end: i64, status: u8) -> RunRow {
    RunRow {
        key: key(),
        session: "s".into(),
        start,
        end,
        status,
    }
}

fn call(writer: &str, start: i64, end: i64) -> ToolCall {
    ToolCall {
        session: "s".into(),
        writer: writer.into(),
        id: format!("{writer}{start}"),
        start,
        end,
        command: "cargo test".into(),
        description: "run the suite".into(),
        category: "test".into(),
    }
}

fn usage(model: &str, at: i64, cost_micros: Option<u64>) -> Usage {
    Usage {
        at,
        key: key(),
        session: "s".into(),
        message: format!("{model}{at}"),
        child: None,
        model: model.into(),
        provider: None,
        tokens: [100, 2_000, 30_000, 400],
        cost_micros,
    }
}

fn stored() -> Stored {
    let mut stored = Stored::default();
    stored.agents.push(AgentRow {
        key: key(),
        harness: "claude".into(),
        project: "dashboard".into(),
        title: "Port the dashboard".into(),
        session: Some("s".into()),
        observed_at: 50_000,
        ended_at: None,
        cwd: None,
        parent: None,
    });
    stored.runs.extend([
        run(50_000, 100_000, 1),
        run(100_000, 150_000, 5),
        run(150_000, 400_000, 1),
        run(400_000, 450_000, 3),
        run(450_000, 600_000, 4),
        run(600_000, 900_000, 2),
    ]);
    stored.children.extend([
        Closed {
            session: "s".into(),
            id: "child".into(),
            label: "Explore".into(),
            start: 200_000,
            end: 300_000,
            suspect: false,
            kind: switchboard::model::events::ChildKind::Plain,
        },
        Closed {
            session: "s".into(),
            id: "ghost".into(),
            label: "Explore".into(),
            start: 310_000,
            end: 320_000,
            suspect: true,
            kind: switchboard::model::events::ChildKind::Plain,
        },
        Closed {
            session: "s".into(),
            id: "worker".into(),
            label: "workflow-subagent".into(),
            start: 460_000,
            end: 560_000,
            suspect: false,
            kind: switchboard::model::events::ChildKind::Plain,
        },
    ]);
    stored.attention.push(ClosedAttention {
        session: "s".into(),
        id: "child".into(),
        start: 250_000,
        end: 260_000,
        user_input: true,
        placeholder: false,
    });
    stored.tool_waits.extend([
        ClosedWait {
            session: "s".into(),
            writer: "".into(),
            start: 160_000,
            end: 200_000,
        },
        ClosedWait {
            session: "s".into(),
            writer: "child".into(),
            start: 210_000,
            end: 240_000,
        },
    ]);
    stored
        .tool_calls
        .extend([call("", 160_000, 200_000), call("child", 210_000, 240_000)]);
    stored.workflows.push(Run {
        session: "s".into(),
        id: "wf_build".into(),
        label: "build-and-review".into(),
        start: 450_000,
        last_activity: 560_000,
        end: Some(600_000),
        status: "completed".into(),
        updated_at: 600_000,
    });
    stored.workers.push(Worker {
        session: "s".into(),
        id: "worker".into(),
        workflow: "wf_build".into(),
        description: "impl:task".into(),
        phase: "Implement".into(),
    });
    stored.activity.extend([(120_000, true), (700_000, false)]);
    stored
        .focus
        .extend([(130_000, Focus::Local(key())), (500_000, Focus::None)]);
    stored
}

fn timeline() -> Value {
    timeline_with(&Default::default())
}

fn timeline_with(settings: &switchboard::pricing::Settings) -> Value {
    let history = History {
        version: 3,
        generated_at: 950_000,
        agents: Vec::new(),
        usage: vec![
            usage("claude-opus-5-5", 300_000, None),
            usage("unlisted-model", 320_000, Some(1_500)),
        ],
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let prices = switchboard::pricing::Catalog::parse(
        &json!({"data": [{"id": "anthropic/claude-opus-5.5", "pricing": {"prompt": "0.000004", "completion": "0.00002"}}]}),
        900_000,
    )
    .unwrap();
    let plan = [
        switchboard::plan::Sample {
            provider: "claude".into(),
            limit: "weekly_all".into(),
            label: "Weekly".into(),
            model: None,
            at: 200_000,
            percent: 40.0,
            resets_at: Some(5_000_000),
        },
        switchboard::plan::Sample {
            provider: "claude".into(),
            limit: "weekly_all".into(),
            label: "Weekly".into(),
            model: None,
            at: 400_000,
            percent: 42.5,
            resets_at: None,
        },
    ];
    switchboard::view::envelope_priced(
        history,
        &window(),
        &stored(),
        Some(&prices),
        settings,
        &plan,
    )
}

fn settings() -> Value {
    let path = common::scratch(format!(
        "switchboard-web-payloads-{}.json",
        std::process::id()
    ));
    std::fs::write(&path, r#"{"away_after_ms": 90000, "switch_flicker_ms": 0}"#).unwrap();
    // SAFETY: this test binary reads the variable only here, on this thread.
    unsafe { std::env::set_var("SWITCHBOARD_DASHBOARD_SETTINGS", &path) };
    let settings = switchboard::config::dashboard_settings().unwrap();
    // SAFETY: as above.
    unsafe { std::env::remove_var("SWITCHBOARD_DASHBOARD_SETTINGS") };
    settings
}

fn summaries() -> Value {
    let dir = common::scratch(format!(
        "switchboard-web-payloads-summaries-{}",
        std::process::id()
    ));
    let record = switchboard::summary::Record {
        name: "Port the dashboard".into(),
        description: "Moved the dashboard to TypeScript.".into(),
        tasks: vec!["convert the model".into(), "port the tests".into()],
        summary: "The page is typed and its tests pass.".into(),
    };
    switchboard::summary::store(&dir, "s", &record, 900_000).unwrap();
    switchboard::summary::served(&dir)
}

fn waits() -> Value {
    let inputs = switchboard::waits::Inputs {
        calls: vec![call("", 160_000, 200_000), call("child", 210_000, 240_000)],
        permission: vec![("s".into(), "child".into(), 220_000, 225_000)],
        projects: [("s".to_string(), "dashboard".to_string())].into(),
    };
    switchboard::waits::summarize(&window(), &inputs)
}

// The attention build adds operator and readers; they have their own fixture.
fn without_attention(mut value: Value) -> Value {
    if let Some(fields) = value.as_object_mut() {
        fields.remove("operator");
        fields.remove("readers");
    }
    value
}

fn render(types: &[&str], samples: &[(&str, &str, Value)]) -> String {
    let mut out = String::from(
        "// Generated by tests/web_payloads.rs from the daemon's serializers; do not edit.\n",
    );
    out.push_str(&format!(
        "// Regenerate with {WRITE}=1 cargo test --test web_payloads.\n"
    ));
    out.push_str(&format!(
        "import type {{ {} }} from \"../types.ts\";\n",
        types.join(", ")
    ));
    for (name, ty, value) in samples {
        out.push_str(&format!(
            "\nexport const {name} = {} satisfies {ty};\n",
            serde_json::to_string_pretty(value).unwrap()
        ));
    }
    out
}

fn check(file: &str, text: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("web/fixtures")
        .join(file);
    if std::env::var_os(WRITE).is_some() {
        std::fs::write(&path, text).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    if committed != text {
        eprintln!(
            "----- BEGIN web/fixtures/{file} -----\n{text}----- END web/fixtures/{file} -----"
        );
    }
    assert!(
        committed == text,
        "web/fixtures/{file} is out of date with the serializers; regenerate it with {WRITE}=1 cargo test --test web_payloads and run tsc in web/"
    );
}

#[test]
fn should_match_the_committed_fixture_when_the_serializers_render_each_payload() {
    let text = render(
        &[
            "SettingsPayload",
            "SummariesPayload",
            "TimelineEnvelope",
            "WaitsPayload",
        ],
        &[
            (
                "timeline",
                "TimelineEnvelope",
                without_attention(timeline()),
            ),
            (
                "unpriced",
                "TimelineEnvelope",
                without_attention(timeline_with(&pricing_off())),
            ),
            ("settings", "SettingsPayload", settings()),
            ("summaries", "SummariesPayload", summaries()),
            ("waits", "WaitsPayload", waits()),
        ],
    );
    check("payloads.ts", &text);
}

fn pricing_off() -> switchboard::pricing::Settings {
    switchboard::pricing::Settings {
        off: true,
        billing: Vec::new(),
    }
}

#[test]
fn should_carry_no_cost_or_route_when_pricing_is_off() {
    let data = timeline_with(&pricing_off());
    let totals = &data["totals"];
    for key in [
        "cost_usd",
        "spend_usd",
        "plan_usd",
        "unpriced_models",
        "prices_fetched_at",
    ] {
        assert!(totals.get(key).is_none(), "totals carry {key}: {totals}");
    }
    assert!(totals["plan"].get("unattributed").is_none());
    assert!(!totals["plan"]["limits"].as_array().unwrap().is_empty());
    assert_eq!(totals["tok_out"], 4_000);
    let session = &data["detail"]["sessions"]["s"];
    assert!(session.get("plan_share").is_none(), "{session}");
    let usage = session["usage"].as_array().unwrap();
    assert_eq!(usage.len(), 2);
    for report in usage {
        for key in ["cost_usd", "estimated_usd", "route"] {
            assert!(report.get(key).is_none(), "usage carries {key}: {report}");
        }
        assert!(report["tokens"]["output"].is_number());
    }
    let text = data.to_string();
    assert!(!text.contains("cost") && !text.contains("usd"), "{text}");
}

#[test]
fn should_route_each_session_by_its_billing_line_when_pricing_is_on() {
    let settings = switchboard::config::resolve_pricing(Some("billing metered claude\n")).unwrap();
    let data = timeline_with(&settings);
    let usage = data["detail"]["sessions"]["s"]["usage"].as_array().unwrap();
    assert!(
        usage.iter().all(|report| report["route"] == "metered"),
        "{usage:?}"
    );
    assert!(data["totals"]["spend_usd"].is_number());
    assert_eq!(data["totals"]["plan_usd"], 0.0);
    let data = timeline();
    let usage = data["detail"]["sessions"]["s"]["usage"].as_array().unwrap();
    assert!(
        usage.iter().all(|report| report["route"] == "plan"),
        "{usage:?}"
    );
}

#[test]
fn should_route_a_stored_session_by_its_directory_when_the_agent_is_a_ghost() {
    let settings =
        switchboard::config::resolve_pricing(Some("billing metered claude /home/user/work\n"))
            .unwrap();
    let history = |stored: &Stored| {
        let history = History {
            version: 3,
            generated_at: 950_000,
            agents: Vec::new(),
            usage: vec![usage("claude-opus-5-5", 300_000, None)],
            activity: Vec::new(),
            focus: Vec::new(),
        };
        switchboard::view::envelope_priced(history, &window(), stored, None, &settings, &[])
    };
    let mut stored = stored();
    stored.agents[0].cwd = Some("/home/user/work/app".into());
    let data = history(&stored);
    assert_eq!(
        data["detail"]["sessions"]["s"]["usage"][0]["route"],
        "metered"
    );
    stored.agents[0].cwd = Some("/home/user/workshop".into());
    let data = history(&stored);
    assert_eq!(data["detail"]["sessions"]["s"]["usage"][0]["route"], "plan");
}

#[test]
fn should_fill_every_lane_field_when_the_sample_timeline_renders() {
    let data = timeline();
    let lane = &data["lanes"][0];
    for field in [
        "before",
        "children",
        "workflows",
        "focus",
        "tool_waits",
        "tool_calls",
    ] {
        let value = &lane[field];
        assert!(
            !value.is_null() && value.as_array().is_none_or(|list| !list.is_empty()),
            "the sample lane has no {field}: {lane}"
        );
    }
    let children = lane["children"].as_array().unwrap();
    assert!(
        children
            .iter()
            .any(|child| child["suspect_reason"].is_string())
    );
    assert!(
        children
            .iter()
            .any(|child| child["workflow_id"].is_string())
    );
    assert!(
        children
            .iter()
            .any(|child| !child["attention"].as_array().unwrap().is_empty())
    );
    assert!(!data["activity"].as_array().unwrap().is_empty());
    assert!(
        !data["totals"]["plan"]["limits"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        data["detail"]["sessions"]["s"]["usage"]
            .as_array()
            .is_some_and(|usage| usage.len() == 2)
    );
}

#[cfg(feature = "attention")]
#[test]
fn should_match_the_committed_attention_fixture_when_the_serializers_render_operator_rows() {
    use switchboard::{
        history::Edge,
        model::operator::{Ctx, OperatorRow, Reason, Who},
    };
    let mut stored = stored();
    let session = Ctx::Session(Who::Local(key()));
    let project = Ctx::Project("/work/dashboard".into());
    stored.operator.extend([
        OperatorRow::Context {
            start: 130_000,
            end: 300_000,
            ctx: session.clone(),
        },
        OperatorRow::Switch {
            at: 300_000,
            from: session,
            to: project.clone(),
            reason: Reason::Project,
        },
        OperatorRow::Context {
            start: 300_000,
            end: 360_000,
            ctx: project,
        },
        OperatorRow::Recovery {
            start: 300_000,
            end: 360_000,
        },
        OperatorRow::Away {
            start: 700_000,
            end: 800_000,
        },
    ]);
    stored.operator_since = Some(120_000);
    stored.readers.extend([
        (
            200_000,
            Edge::ReaderAttach {
                pid: 9,
                starttime: 3,
                window: 2,
                resource: "/docs/plan.md".into(),
                title: "Plan".into(),
                agent: None,
                session: Some("s".into()),
            },
        ),
        (260_000, Edge::ReaderDetach { pid: 9 }),
    ]);
    let history = History {
        version: 3,
        generated_at: 950_000,
        agents: Vec::new(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let data = switchboard::view::envelope_priced(
        history,
        &window(),
        &stored,
        None,
        &Default::default(),
        &[],
    );
    assert!(!data["operator"]["switches"].as_array().unwrap().is_empty());
    assert!(!data["readers"].as_array().unwrap().is_empty());
    let text = render(
        &["TimelineEnvelope"],
        &[("timeline", "TimelineEnvelope", data)],
    );
    check("attention.ts", &text);
}
