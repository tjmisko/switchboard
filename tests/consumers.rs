use switchboard::{feed, live::LiveView, utils};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/live/live-v2.json")).unwrap()
}

#[test]
fn should_publish_version_two_with_status_names_when_view_is_serialized() {
    let json = LiveView::default().json();
    assert_eq!(json["v"], 2);
    assert_eq!(json["targets"], json!([]));
    let named: Vec<_> = (0u8..=7).map(switchboard::live::status_name).collect();
    assert_eq!(
        named,
        ["unknown", "working", "idle", "permission", "delegating", "suspended", "limited", "unknown"]
    );
}

#[test]
fn should_report_wm_and_terminals_when_capabilities_are_probed() {
    let caps = feed::capabilities();
    assert!(caps["terminals"].is_array());
    assert!(caps["wm"].is_string());
}

#[test]
fn should_emit_one_clickable_cell_per_session_when_rendering_polybar() {
    let out = feed::polybar(&fixture(), &json!({}));
    assert_eq!(out.matches("%{A1:").count(), 2);
    assert!(out.contains("%{F#f38ba8}\u{25cf}%{F-} demo \u{b7} fix the parser"));
    assert!(out.contains("%{u#fab387}%{+u}"));
    assert!(out.contains("switchboard focus boot\\:00000000000000000000000000000001\\:pid\\:42\\:start\\:100:}"));
}

#[test]
fn should_escape_percent_when_title_contains_polybar_syntax() {
    let out = feed::polybar(&fixture(), &json!({}));
    assert!(out.contains("100%% done: now "));
    assert!(!out.contains('\x1b'));
    assert!(!out.contains('\t'));
    assert!(!out.contains("100% done"));
}

#[test]
fn should_print_nothing_when_there_are_no_sessions() {
    assert_eq!(feed::polybar(&json!({}), &json!({})), "");
    assert_eq!(feed::pick(&json!({"targets": []}), &json!({})), "");
}

#[test]
fn should_print_four_tab_fields_per_session_when_picking() {
    let out = feed::pick(&fixture(), &json!({}));
    let lines: Vec<Vec<&str>> = out.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|f| f.len() == 4));
    assert_eq!(lines[0][0], "boot:00000000000000000000000000000001:pid:42:start:100");
    assert_eq!(lines[0][1], "demo \u{b7} fix the parser");
    assert_eq!(lines[0][2], "2");
    assert_eq!(lines[0][3], "/home/user/demo");
    assert_eq!(lines[1][2], "");
    assert_eq!(lines[1][3], "/home/user/other x");
}

#[test]
fn should_draw_one_line_per_session_when_watching() {
    let body = utils::watch_body(&fixture(), &json!({}));
    assert_eq!(body.lines().count(), 2);
    assert!(body.starts_with("* permission"));
    assert_eq!(utils::watch_body(&json!({}), &json!({})), "no agents\n");
}

#[test]
fn should_strip_control_characters_when_watching_hostile_titles() {
    let body = utils::watch_body(&fixture(), &json!({}));
    assert!(!body.contains('\x1b'));
    assert!(!body.contains('\t'));
}
