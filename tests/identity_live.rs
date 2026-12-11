use serde_json::{Value, json};
use switchboard::{
    Harness, Process, Switchboard,
    federation::*,
    model::events::{Action, ChildObservation, Event, EventKind, Hook, Usage},
    model::live::LiveView,
};

const BOOT: &str = "00000000000000000000000000000001";

fn process() -> Process {
    process_of(Harness::Claude)
}

fn process_of(harness: Harness) -> Process {
    Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn hook(
    action: Action,
    writer: &str,
    model: Option<&str>,
    provider: Option<&str>,
    agent_type: Option<&str>,
) -> Event {
    Event {
        at: 10,
        kind: EventKind::Hook(Hook {
            key: Some(process().process_key().into()),
            session: "s".into(),
            writer: writer.into(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: model.map(Into::into),
            provider: provider.map(Into::into),
            agent_type: agent_type.map(Into::into),
        }),
    }
}

fn usage(model: &str, provider: Option<&str>, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Usage(Usage {
            at,
            key: process().process_key().into(),
            session: "s".into(),
            message: format!("m{at}"),
            child: None,
            model: model.into(),
            provider: provider.map(Into::into),
            tokens: [1, 1, 0, 0],
            cost_micros: None,
        }),
    }
}

fn board() -> Switchboard {
    board_of(Harness::Claude)
}

fn board_of(harness: Harness) -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process_of(harness)),
    });
    board
}

fn target(board: &Switchboard) -> Value {
    LiveView::new(board, 1, 100).json()["targets"][0].clone()
}

#[test]
fn should_seed_model_and_provider_from_session_start_when_no_usage_has_arrived() {
    let mut board = board();
    board.apply(hook(
        Action::SessionStart,
        "",
        Some("claude-a"),
        Some("bedrock"),
        None,
    ));
    let t = target(&board);
    assert_eq!(t["model"], "claude-a");
    assert_eq!(t["provider"], "bedrock");
}

#[test]
fn should_prefer_the_latest_usage_model_over_the_session_start_model() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", Some("claude-a"), None, None));
    board.apply(usage("claude-b", None, 20));
    assert_eq!(target(&board)["model"], "claude-b");
    board.apply(hook(Action::RunStart, "", Some("claude-a"), None, None));
    assert_eq!(target(&board)["model"], "claude-b");
}

#[test]
fn should_show_the_latest_model_when_it_changes_mid_session() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("claude-a", None, 20));
    board.apply(usage("claude-b", None, 30));
    assert_eq!(target(&board)["model"], "claude-b");
}

#[test]
fn should_keep_the_hook_provider_when_claude_usage_has_none() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, Some("vertex"), None));
    board.apply(usage("claude-a", None, 20));
    assert_eq!(target(&board)["provider"], "vertex");
}

#[test]
fn should_take_the_provider_from_pi_usage_when_it_carries_one() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("m", Some("openrouter"), 20));
    assert_eq!(target(&board)["provider"], "openrouter");
}

#[test]
fn should_emit_null_provider_and_model_when_none_is_known() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    let t = target(&board);
    assert!(t.as_object().unwrap().contains_key("provider"));
    assert!(t.as_object().unwrap().contains_key("model"));
    assert_eq!(t["provider"], Value::Null);
    assert_eq!(t["model"], Value::Null);
}

#[test]
fn should_ignore_an_empty_usage_model_when_a_model_is_known() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", Some("claude-a"), None, None));
    board.apply(usage("", None, 20));
    assert_eq!(target(&board)["model"], "claude-a");
}

#[test]
fn should_ignore_usage_when_it_names_another_session() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", Some("claude-a"), None, None));
    let mut other = usage("claude-b", None, 20);
    if let EventKind::Usage(u) = &mut other.kind {
        u.session = "other".into();
    }
    board.apply(other);
    assert_eq!(target(&board)["model"], "claude-a");
}

#[test]
fn should_keep_agent_equal_to_harness_for_old_readers() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    let t = target(&board);
    assert_eq!(t["agent"], t["harness"]);
    assert_eq!(t["harness"], "claude");
    assert_eq!(LiveView::new(&board, 1, 100).json()["v"], 2);
}

#[test]
fn should_label_a_hook_first_child_with_its_agent_type() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(hook(
        Action::AttentionRaise,
        "a1",
        None,
        None,
        Some("Explore"),
    ));
    let t = target(&board);
    assert_eq!(
        t["subagents"],
        json!([{"id": "a1", "type": "Explore", "open": true}])
    );
}

#[test]
fn should_not_overwrite_a_child_label_when_a_hook_carries_an_agent_type() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(Event {
        at: 12,
        kind: EventKind::ChildObserved(ChildObservation {
            key: process().process_key().into(),
            session: "s".into(),
            id: "a1".into(),
            label: "general-purpose".into(),
            start: 11,
            last_activity: 12,
            end: None,
            blocking: false,
            in_flight: false,
            kind: switchboard::model::events::ChildKind::Plain,
        }),
    });
    board.apply(hook(Action::RunStart, "a1", None, None, Some("Explore")));
    assert_eq!(target(&board)["subagents"][0]["type"], "general-purpose");
}

#[test]
fn should_expose_subagents_with_id_and_type_in_live_json() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(Event {
        at: 12,
        kind: EventKind::ChildObserved(ChildObservation {
            key: process().process_key().into(),
            session: "s".into(),
            id: "a1".into(),
            label: "Explore".into(),
            start: 11,
            last_activity: 12,
            end: Some(13),
            blocking: false,
            in_flight: false,
            kind: switchboard::model::events::ChildKind::Plain,
        }),
    });
    let subs = target(&board)["subagents"].clone();
    assert_eq!(subs[0]["id"], "a1");
    assert_eq!(subs[0]["type"], "Explore");
    assert_eq!(subs[0]["open"], false);
}

#[test]
fn should_emit_an_empty_subagent_list_when_there_are_none() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    assert_eq!(target(&board)["subagents"], json!([]));
}

fn snapshot(row: Value) -> Line {
    let bytes = json!({"v": 2, "version": 1, "hostname": "box", "publisher_pid": 9, "publisher_started": 50,
        "publisher_boot": BOOT, "targets": [row]})
    .to_string();
    parse_line(bytes.as_bytes()).unwrap()
}

fn base_row() -> Value {
    json!({"pid": 42, "starttime": 100, "boot": BOOT, "title": "t", "project": "p", "session": "s",
        "status": 1, "agent": "claude", "children": 0, "cwd": "/x"})
}

#[test]
fn should_pass_provider_and_model_through_federation() {
    let mut row = base_row();
    row["harness"] = "claude".into();
    row["provider"] = "bedrock".into();
    row["model"] = "claude-a".into();
    row["subagents"] = json!([{"id": "a1", "type": "Explore", "open": true}]);
    let Line::Snapshot { snapshot, .. } = snapshot(row) else {
        panic!()
    };
    let fields = &snapshot.rows[0].fields;
    assert_eq!(fields["harness"], "claude");
    assert_eq!(fields["provider"], "bedrock");
    assert_eq!(fields["model"], "claude-a");
    assert_eq!(
        fields["subagents"],
        json!([{"id": "a1", "type": "Explore", "open": true}])
    );
}

#[test]
fn should_render_a_remote_row_when_it_has_none_of_the_new_keys() {
    let Line::Snapshot { snapshot, .. } = snapshot(base_row()) else {
        panic!()
    };
    let fields = &snapshot.rows[0].fields;
    assert_eq!(fields["harness"], "claude");
    assert_eq!(fields["provider"], Value::Null);
    assert_eq!(fields["model"], Value::Null);
    assert_eq!(fields["subagents"], json!([]));
}

#[test]
fn should_drop_malformed_subagents_when_a_remote_row_sends_junk() {
    let mut row = base_row();
    row["subagents"] = json!([1, {"type": "x"}, {"id": "ok", "type": 5, "open": "yes"}]);
    let Line::Snapshot { snapshot, .. } = snapshot(row) else {
        panic!()
    };
    assert_eq!(
        snapshot.rows[0].fields["subagents"],
        json!([{"id": "ok", "type": null, "open": false}])
    );
}

fn subagent_usage(model: &str, provider: Option<&str>, at: i64) -> Event {
    let mut event = usage(model, provider, at);
    if let EventKind::Usage(u) = &mut event.kind {
        u.message = format!("a1:m{at}");
        u.child = Some("a1".into());
    }
    event
}

#[test]
fn should_keep_the_lead_model_when_a_subagent_usage_names_another_model() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("opus", None, 20));
    board.apply(subagent_usage("haiku", None, 30));
    assert_eq!(target(&board)["model"], "opus");
}

#[test]
fn should_update_the_model_when_the_lead_usage_names_a_new_model_after_a_subagent() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("opus", None, 20));
    board.apply(subagent_usage("haiku", None, 30));
    board.apply(usage("sonnet", None, 40));
    assert_eq!(target(&board)["model"], "sonnet");
}

#[test]
fn should_fill_a_missing_provider_from_subagent_usage_but_not_change_a_set_one() {
    let mut board = board();
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(subagent_usage("haiku", Some("bedrock"), 20));
    assert_eq!(target(&board)["provider"], "bedrock");
    board.apply(subagent_usage("haiku", Some("vertex"), 30));
    assert_eq!(target(&board)["provider"], "bedrock");
}

#[test]
fn should_keep_the_pi_lead_model_and_provider_when_a_pi_child_usage_names_others() {
    let mut board = board_of(Harness::Pi);
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("lead-model", Some("lead-provider"), 20));
    let mut child = usage("child-model", Some("child-provider"), 30);
    if let EventKind::Usage(u) = &mut child.kind {
        u.message = "019aaaaa-0000-7000-8000-00000000000c:resp-1".into();
        u.child = Some("019aaaaa-0000-7000-8000-00000000000c".into());
    }
    board.apply(child);
    assert_eq!(target(&board)["model"], "lead-model");
    assert_eq!(target(&board)["provider"], "lead-provider");
}

#[test]
fn should_follow_codex_usage_with_a_colon_when_it_names_no_child() {
    let mut board = board_of(Harness::Codex);
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("first", None, 20));
    let mut lead = usage("second", None, 30);
    if let EventKind::Usage(u) = &mut lead.kind {
        u.message = "turn:30".into();
    }
    board.apply(lead);
    assert_eq!(target(&board)["model"], "second");
}

#[test]
fn should_keep_the_lead_model_when_child_usage_has_no_colon_in_its_id() {
    let mut board = board_of(Harness::Opencode);
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("lead", None, 20));
    let mut child = usage("child", None, 30);
    if let EventKind::Usage(u) = &mut child.kind {
        u.child = Some("c1".into());
    }
    board.apply(child);
    assert_eq!(target(&board)["model"], "lead");
}

#[test]
fn should_follow_the_pi_lead_model_when_its_provider_response_id_contains_a_colon() {
    let mut board = board_of(Harness::Pi);
    board.apply(hook(Action::SessionStart, "", None, None, None));
    board.apply(usage("first", Some("lead-provider"), 20));
    let line = json!({"type": "message", "message": {"role": "assistant",
        "responseId": "chatcmpl:abc", "model": "second", "provider": "other-provider",
        "usage": {"input": 1, "output": 1}, "timestamp": 30}});
    let lead = switchboard::pi::usage(&line, process().process_key(), "s", None).unwrap();
    let EventKind::Usage(u) = &lead.kind else {
        panic!("not usage");
    };
    assert_eq!(u.message, "chatcmpl:abc");
    assert_eq!(u.child, None);
    board.apply(lead);
    assert_eq!(target(&board)["model"], "second");
    assert_eq!(target(&board)["provider"], "other-provider");
}
