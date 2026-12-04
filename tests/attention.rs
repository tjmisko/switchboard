use switchboard::model::status::Status;
use switchboard::{
    Harness,
    model::events::{Action, Hook},
    model::live::Target,
    model::spans::Spans,
    nav::attention_target,
    process::ProcessKey,
};

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 1,
        boot: 1,
    }
}

fn rows(statuses: &[u8]) -> Vec<Target> {
    statuses
        .iter()
        .enumerate()
        .map(|(i, status)| Target {
            key: key(i as i32 + 1).into(),
            location: Some(switchboard::model::location::Location::Tty(i as i32 + 1)),
            title: String::new(),
            project: String::new(),
            session: None,
            observed_at: 0,
            status: switchboard::model::status::Status::from_u8(*status),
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
        })
        .collect()
}

#[test]
fn should_return_nothing_when_there_are_no_rows() {
    assert_eq!(attention_target(&[], None), None);
}

#[test]
fn should_pick_the_permission_row_when_idle_rows_exist() {
    assert_eq!(
        attention_target(&rows(&[2, 3, 2]), None),
        Some(key(2).into())
    );
}

#[test]
fn should_move_to_permission_when_focus_is_on_an_idle_row() {
    assert_eq!(
        attention_target(&rows(&[3, 2, 2]), Some(key(2).into())),
        Some(key(1).into())
    );
}

#[test]
fn should_cycle_permission_peers_to_the_right_of_focus() {
    let r = rows(&[3, 3, 3]);
    assert_eq!(
        attention_target(&r, Some(key(1).into())),
        Some(key(2).into())
    );
    assert_eq!(
        attention_target(&r, Some(key(3).into())),
        Some(key(1).into())
    );
}

#[test]
fn should_stay_on_the_only_permission_row_when_it_is_focused_and_idle_rows_exist() {
    assert_eq!(
        attention_target(&rows(&[3, 2, 1]), Some(key(1).into())),
        None
    );
}

#[test]
fn should_stay_on_the_only_idle_row_when_it_is_focused_between_working_rows() {
    assert_eq!(
        attention_target(&rows(&[1, 2, 1]), Some(key(2).into())),
        None
    );
}

#[test]
fn should_move_to_the_only_idle_row_when_focus_is_on_a_working_row() {
    let r = rows(&[1, 2, 1]);
    assert_eq!(
        attention_target(&r, Some(key(1).into())),
        Some(key(2).into())
    );
    assert_eq!(
        attention_target(&r, Some(key(3).into())),
        Some(key(2).into())
    );
}

#[test]
fn should_move_to_the_only_working_row_when_nothing_is_focused() {
    assert_eq!(attention_target(&rows(&[1]), None), Some(key(1).into()));
}

#[test]
fn should_stay_on_the_only_working_row_when_it_is_focused() {
    assert_eq!(attention_target(&rows(&[1, 0]), Some(key(1).into())), None);
}

#[test]
fn should_never_reach_working_when_a_permission_row_exists() {
    assert_eq!(
        attention_target(&rows(&[3, 1, 4]), Some(key(1).into())),
        None
    );
}

#[test]
fn should_never_reach_working_or_delegating_when_an_idle_row_exists() {
    let r = rows(&[2, 1, 4]);
    assert_eq!(attention_target(&r, Some(key(1).into())), None);
    assert_eq!(
        attention_target(&r, Some(key(2).into())),
        Some(key(1).into())
    );
    assert_eq!(
        attention_target(&r, Some(key(3).into())),
        Some(key(1).into())
    );
}

#[test]
fn should_cycle_working_rows_when_nothing_more_urgent_exists() {
    let r = rows(&[1, 4, 1]);
    assert_eq!(
        attention_target(&r, Some(key(3).into())),
        Some(key(1).into())
    );
}

#[test]
fn should_exclude_unknown_rows_when_choosing() {
    assert_eq!(attention_target(&rows(&[0, 0]), None), None);
    assert_eq!(attention_target(&rows(&[0, 1]), None), Some(key(2).into()));
}

#[test]
fn should_start_from_the_left_when_the_focused_row_is_gone() {
    assert_eq!(
        attention_target(&rows(&[3, 3]), Some(key(99).into())),
        Some(key(1).into())
    );
}

#[test]
fn should_return_nothing_when_the_only_ringed_row_is_focused() {
    assert_eq!(attention_target(&rows(&[3, 0]), Some(key(1).into())), None);
}

fn prompt_hook(action: Action, correlation: Option<&str>, tool: &str, user_input: bool) -> Hook {
    Hook {
        key: None,
        session: "s".into(),
        writer: String::new(),
        correlation: correlation.map(String::from),
        action,
        user_input,
        label: None,
        tool: Some(tool.into()),
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

fn hold_one_red_through_prompt(tool: &str) {
    let mut spans = Spans::default();
    spans.apply(
        &prompt_hook(Action::AttentionRaise, Some("c1"), tool, true),
        100,
    );
    spans.apply(&prompt_hook(Action::AttentionRaise, None, tool, false), 200);
    assert_eq!(
        spans.attention.iter().filter(|s| s.end.is_none()).count(),
        1
    );
    assert_eq!(spans.status(), Status::Permission);
    spans.apply(
        &prompt_hook(Action::AttentionClear, Some("c1"), tool, false),
        300,
    );
    assert_ne!(spans.status(), Status::Permission);
}

#[test]
fn should_hold_one_red_through_pretooluse_permissionrequest_and_clear_it_at_posttooluse_for_askuserquestion()
 {
    hold_one_red_through_prompt("AskUserQuestion");
}

#[test]
fn should_hold_one_red_through_pretooluse_permissionrequest_and_clear_it_at_posttooluse_for_exitplanmode()
 {
    hold_one_red_through_prompt("ExitPlanMode");
}

fn root_tool_hook(action: Action, correlation: &str) -> Hook {
    prompt_hook(action, Some(correlation), "Bash", false)
}

fn root_stop_hook() -> Hook {
    Hook {
        tool: None,
        hint: false,
        ..prompt_hook(Action::RunEnd, None, "", false)
    }
}

fn open_root_runs(spans: &Spans) -> usize {
    spans
        .activity
        .iter()
        .filter(|s| s.writer.is_empty() && s.end.is_none())
        .count()
}

#[test]
fn should_show_the_root_working_when_a_tool_starts_after_its_last_stop_without_a_new_prompt() {
    let mut spans = Spans::default();
    spans.apply(&root_stop_hook(), 100);
    assert_ne!(spans.status(), Status::Working);
    assert!(spans.apply(&root_tool_hook(Action::ToolStart, "t1"), 200));
    assert_eq!(open_root_runs(&spans), 1);
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_end_that_run_at_the_following_stop() {
    let mut spans = Spans::default();
    spans.apply(&root_stop_hook(), 100);
    spans.apply(&root_tool_hook(Action::ToolStart, "t1"), 200);
    assert_eq!(open_root_runs(&spans), 1);
    spans.apply(&root_stop_hook(), 300);
    assert_eq!(open_root_runs(&spans), 0);
    let run = spans.activity.iter().find(|s| s.writer.is_empty()).unwrap();
    assert_eq!(run.end, Some(300));
    assert_ne!(spans.status(), Status::Working);
}

#[test]
fn should_clear_a_stale_root_red_when_the_root_starts_another_tool() {
    let mut spans = Spans::default();
    spans.apply(&root_tool_hook(Action::ToolStart, "t1"), 100);
    spans.apply(&root_tool_hook(Action::AttentionRaise, "t1"), 150);
    assert_eq!(spans.status(), Status::Permission);
    assert!(spans.apply(&root_tool_hook(Action::ToolStart, "t2"), 200));
    assert_eq!(
        spans.attention.iter().filter(|s| s.end.is_none()).count(),
        0
    );
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_not_reopen_a_run_for_a_child_tool_start() {
    let mut spans = Spans::default();
    spans.apply(&root_stop_hook(), 100);
    let child = Hook {
        writer: "child".into(),
        ..root_tool_hook(Action::ToolStart, "t1")
    };
    assert!(!spans.apply(&child, 200));
    assert!(spans.activity.is_empty());
    assert_ne!(spans.status(), Status::Working);
}

#[test]
fn should_show_the_root_working_when_a_clear_arrives_after_its_last_stop() {
    let mut spans = Spans::default();
    spans.apply(&root_stop_hook(), 100);
    assert!(spans.apply(&root_tool_hook(Action::AttentionClear, "t1"), 200));
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_not_reopen_a_run_when_a_tool_less_clear_arrives_after_the_stop() {
    let mut spans = Spans::default();
    spans.apply(&root_stop_hook(), 100);
    let clear = Hook {
        tool: None,
        hint: false,
        ..root_tool_hook(Action::AttentionClear, "pi-dialog")
    };
    spans.apply(&clear, 200);
    assert_eq!(open_root_runs(&spans), 0);
    assert_ne!(spans.status(), Status::Working);
}

#[test]
fn should_clear_a_root_permission_red_when_the_user_submits_a_new_prompt() {
    let mut spans = Spans::default();
    spans.apply(&root_tool_hook(Action::AttentionRaise, "t1"), 100);
    assert_eq!(spans.status(), Status::Permission);
    assert!(spans.apply(&prompt_hook(Action::RunStart, None, "", true), 200));
    assert_eq!(
        spans.attention.iter().filter(|s| s.end.is_none()).count(),
        0
    );
    assert_eq!(spans.status(), Status::Working);
}

#[test]
fn should_keep_a_child_permission_red_when_the_root_submits_a_new_prompt() {
    let mut spans = Spans::default();
    let child = Hook {
        writer: "child".into(),
        ..root_tool_hook(Action::AttentionRaise, "t1")
    };
    spans.apply(&child, 100);
    spans.apply(&prompt_hook(Action::RunStart, None, "", true), 200);
    assert_eq!(
        spans.attention.iter().filter(|s| s.end.is_none()).count(),
        1
    );
    assert_eq!(spans.status(), Status::Permission);
}

#[test]
fn should_return_nothing_when_the_only_permission_row_is_suspended() {
    let mut rows = rows(&[3]);
    rows[0].suspended = true;
    assert_eq!(attention_target(&rows, None), None);
}

#[test]
fn should_pick_the_idle_row_when_the_permission_row_is_suspended() {
    let mut rows = rows(&[3, 2]);
    rows[0].suspended = true;
    assert_eq!(attention_target(&rows, None), Some(key(2).into()));
}
