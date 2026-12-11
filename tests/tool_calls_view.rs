use switchboard::{
    model::events::ToolCall,
    process::ProcessKey,
    settled::{AgentRow, ClosedAttention, ClosedWait, RunRow},
    stored::Stored,
    view::{History, Window, envelope_stored},
};

fn window() -> Window {
    Window {
        day: "test".into(),
        start: 0,
        end: 1_000_000,
    }
}

fn history() -> History {
    History {
        version: 1,
        generated_at: 500_000,
        agents: Vec::new(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    }
}

fn lane_stored(statuses: &[(i64, i64, u8)]) -> Stored {
    let key = || {
        ProcessKey {
            pid: 1,
            starttime: 1,
            boot: 1,
        }
        .into()
    };
    let mut stored = Stored::default();
    stored.agents.push(AgentRow {
        key: key(),
        harness: "claude".into(),
        project: "p".into(),
        title: "t".into(),
        session: Some("s".into()),
        observed_at: 0,
        ended_at: None,
        cwd: None,
        parent: None,
    });
    for (start, end, status) in statuses {
        stored.runs.push(RunRow {
            key: key(),
            session: "s".into(),
            start: *start,
            end: *end,
            status: *status,
        });
    }
    stored
}

fn wait(writer: &str, start: i64, end: i64) -> ClosedWait {
    ClosedWait {
        session: "s".into(),
        writer: writer.into(),
        start,
        end,
    }
}

fn call(session: &str, writer: &str, start: i64, end: i64) -> ToolCall {
    ToolCall {
        session: session.into(),
        writer: writer.into(),
        id: format!("{session}{writer}{start}"),
        start,
        end,
        command: "cargo test".into(),
        description: "run".into(),
        category: "cargo test".into(),
    }
}

fn child_closed(id: &str, start: i64, end: i64) -> switchboard::children::Closed {
    switchboard::children::Closed {
        session: "s".into(),
        id: id.into(),
        label: "subagent".into(),
        start,
        end,
        suspect: false,
        kind: switchboard::model::events::ChildKind::Plain,
    }
}

#[test]
fn should_subtract_permission_status_from_lane_waits_when_the_lane_waited_for_approval() {
    let mut stored = lane_stored(&[
        (10_000, 20_000, 1),
        (20_000, 30_000, 3),
        (30_000, 60_000, 1),
    ]);
    stored.tool_waits.push(wait("", 15_000, 40_000));
    let data = envelope_stored(history(), &window(), &stored);
    assert_eq!(
        data["lanes"][0]["tool_waits"],
        serde_json::json!([[15_000, 5_000], [30_000, 10_000]])
    );
}

#[test]
fn should_leave_lane_waits_whole_when_no_permission_overlaps() {
    let mut stored = lane_stored(&[(10_000, 20_000, 3), (20_000, 60_000, 1)]);
    stored.tool_waits.push(wait("", 25_000, 40_000));
    let data = envelope_stored(history(), &window(), &stored);
    assert_eq!(
        data["lanes"][0]["tool_waits"],
        serde_json::json!([[25_000, 15_000]])
    );
}

#[test]
fn should_drop_a_lane_wait_when_permission_covers_it_entirely() {
    let mut stored = lane_stored(&[
        (10_000, 20_000, 1),
        (20_000, 50_000, 3),
        (50_000, 60_000, 1),
    ]);
    stored.tool_waits.push(wait("", 25_000, 40_000));
    let data = envelope_stored(history(), &window(), &stored);
    assert_eq!(data["lanes"][0]["tool_waits"], serde_json::json!([]));
}

#[test]
fn should_subtract_attention_from_child_waits_when_the_child_waited_for_approval() {
    let mut stored = lane_stored(&[(1_000, 90_000, 1)]);
    stored.children.push(child_closed("a", 5_000, 80_000));
    stored.attention.push(ClosedAttention {
        session: "s".into(),
        id: "a".into(),
        start: 20_000,
        end: 30_000,
        user_input: false,
        placeholder: false,
    });
    stored.tool_waits.push(wait("a", 10_000, 50_000));
    stored.tool_waits.push(wait("", 10_000, 50_000));
    let data = envelope_stored(history(), &window(), &stored);
    assert_eq!(
        data["lanes"][0]["children"][0]["tool_waits"],
        serde_json::json!([[10_000, 10_000], [30_000, 20_000]])
    );
    assert_eq!(
        data["lanes"][0]["tool_waits"],
        serde_json::json!([[10_000, 40_000]])
    );
}

#[test]
fn should_serve_tool_calls_clipped_to_the_window_when_they_cross_its_edges() {
    let window = Window {
        day: "test".into(),
        start: 100_000,
        end: 200_000,
    };
    let mut stored = lane_stored(&[(110_000, 190_000, 1)]);
    stored.tool_calls.push(call("s", "", 90_000, 120_000));
    stored.tool_calls.push(call("s", "", 150_000, 250_000));
    let data = envelope_stored(history(), &window, &stored);
    assert_eq!(
        data["lanes"][0]["tool_calls"],
        serde_json::json!([
            [0, 20_000, "cargo test", "cargo test", "run"],
            [50_000, 50_000, "cargo test", "cargo test", "run"]
        ])
    );
}

#[test]
fn should_serve_child_calls_on_the_child_and_skip_other_sessions_when_calls_are_keyed_by_writer() {
    let mut stored = lane_stored(&[(1_000, 90_000, 1)]);
    stored.children.push(child_closed("a", 5_000, 80_000));
    stored.tool_calls.push(call("s", "a", 10_000, 20_000));
    stored.tool_calls.push(call("other", "", 10_000, 20_000));
    stored.tool_calls.push(call("s", "", 30_000, 31_000));
    let data = envelope_stored(history(), &window(), &stored);
    assert_eq!(
        data["lanes"][0]["children"][0]["tool_calls"],
        serde_json::json!([[10_000, 10_000, "cargo test", "cargo test", "run"]])
    );
    assert_eq!(
        data["lanes"][0]["tool_calls"],
        serde_json::json!([[30_000, 1_000, "cargo test", "cargo test", "run"]])
    );
}

#[test]
fn should_serve_empty_tool_calls_when_there_are_none() {
    let stored = lane_stored(&[(1_000, 90_000, 1)]);
    let data = envelope_stored(history(), &window(), &stored);
    assert_eq!(data["lanes"][0]["tool_calls"], serde_json::json!([]));
}
