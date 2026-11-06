use switchboard::{
    Harness,
    events::{Action, Hook},
    live::Target,
    nav::attention_target,
    process::ProcessKey,
    spans::Spans,
};

fn key(pid: i32) -> ProcessKey {
    ProcessKey { pid, starttime: 1, boot: 1 }
}

fn rows(statuses: &[u8]) -> Vec<Target> {
    statuses
        .iter()
        .enumerate()
        .map(|(i, status)| Target {
            key: key(i as i32 + 1),
            tty: 0,
            title: String::new(),
            project: String::new(),
            session: None,
            observed_at: 0,
            status: *status,
            status_since: 0,
            harness: Harness::Claude,
            cwd: None,
            children: 0,
            children_seen: 0,
            place: None,
        })
        .collect()
}

#[test]
fn should_return_nothing_when_there_are_no_rows() {
    assert_eq!(attention_target(&[], None), None);
}

#[test]
fn should_pick_the_permission_row_when_idle_rows_exist() {
    assert_eq!(attention_target(&rows(&[2, 3, 2]), None), Some(key(2)));
}

#[test]
fn should_move_to_permission_when_focus_is_on_an_idle_row() {
    assert_eq!(attention_target(&rows(&[3, 2, 2]), Some(key(2))), Some(key(1)));
}

#[test]
fn should_cycle_permission_peers_to_the_right_of_focus() {
    let r = rows(&[3, 3, 3]);
    assert_eq!(attention_target(&r, Some(key(1))), Some(key(2)));
    assert_eq!(attention_target(&r, Some(key(3))), Some(key(1)));
}

#[test]
fn should_toggle_to_idle_when_every_permission_row_is_focused() {
    assert_eq!(attention_target(&rows(&[3, 2, 1]), Some(key(1))), Some(key(2)));
}

#[test]
fn should_never_reach_working_when_a_permission_row_exists() {
    assert_eq!(attention_target(&rows(&[3, 1, 4]), Some(key(1))), None);
}

#[test]
fn should_reach_working_and_delegating_when_idle_is_the_top_layer() {
    let r = rows(&[2, 1, 4]);
    assert_eq!(attention_target(&r, Some(key(1))), Some(key(2)));
    assert_eq!(attention_target(&r, Some(key(2))), Some(key(1)));
}

#[test]
fn should_cycle_working_rows_when_nothing_more_urgent_exists() {
    let r = rows(&[1, 4, 1]);
    assert_eq!(attention_target(&r, Some(key(3))), Some(key(1)));
}

#[test]
fn should_exclude_unknown_rows_when_choosing() {
    assert_eq!(attention_target(&rows(&[0, 0]), None), None);
    assert_eq!(attention_target(&rows(&[0, 1]), None), Some(key(2)));
}

#[test]
fn should_start_from_the_left_when_the_focused_row_is_gone() {
    assert_eq!(attention_target(&rows(&[3, 3]), Some(key(99))), Some(key(1)));
}

#[test]
fn should_return_nothing_when_the_only_ringed_row_is_focused() {
    assert_eq!(attention_target(&rows(&[3, 0]), Some(key(1))), None);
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
    }
}

fn hold_one_red_through_prompt(tool: &str) {
    let mut spans = Spans::default();
    spans.apply(&prompt_hook(Action::AttentionRaise, Some("c1"), tool, true), 100);
    spans.apply(&prompt_hook(Action::AttentionRaise, None, tool, false), 200);
    assert_eq!(spans.attention.iter().filter(|s| s.end.is_none()).count(), 1);
    assert_eq!(spans.status(), 3);
    spans.apply(&prompt_hook(Action::AttentionClear, Some("c1"), tool, false), 300);
    assert_ne!(spans.status(), 3);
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
