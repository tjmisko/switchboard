use serde_json::{Value, json};
use switchboard::model::status::Status;
use switchboard::{
    feed,
    model::live::LiveView,
    present::{self, Cell, Feed, Projects},
    utils,
};

fn fixture() -> Value {
    serde_json::from_str(include_str!("fixtures/live/live-v2.json")).unwrap()
}

fn cells_of(view: &Value) -> Vec<Cell> {
    present::cells(&Feed::from_json(view), &Projects::default(), 0)
}

fn polybar(view: &Value) -> String {
    switchboard::bar::format::polybar::line(&cells_of(view))
}

fn pick(view: &Value) -> String {
    switchboard::bar::format::pick::lines(&cells_of(view))
}

fn watch_body(view: &Value) -> String {
    utils::watch_body(&cells_of(view))
}

fn summary_of(view: &Value) -> Value {
    serde_json::from_str(&switchboard::bar::format::summary::bar(&Feed::from_json(
        view,
    )))
    .unwrap()
}

#[test]
fn should_publish_version_two_with_status_names_when_view_is_serialized() {
    let json = LiveView::default().json();
    assert_eq!(json["v"], 2);
    assert_eq!(json["targets"], json!([]));
    let named: Vec<_> = (0u8..=7).map(|n| Status::from_u8(n).name()).collect();
    assert_eq!(
        named,
        [
            "unknown",
            "working",
            "idle",
            "permission",
            "delegating",
            "suspended",
            "limited",
            "waiting"
        ]
    );
}

#[test]
fn should_report_wm_and_terminals_when_capabilities_are_probed() {
    let caps = feed::capabilities();
    assert!(caps["terminals"].is_array());
    assert!(caps["wm"].is_string());
}

#[test]
fn should_list_the_fallback_when_capabilities_are_probed() {
    let expected = if cfg!(target_os = "macos") {
        "app"
    } else {
        "window"
    };
    assert_eq!(feed::capabilities()["fallback"], expected);
}

#[test]
fn should_emit_one_clickable_cell_per_session_when_rendering_polybar() {
    let out = polybar(&fixture());
    assert_eq!(out.matches("%{A1:").count(), 2);
    assert!(out.contains("%{F#f38ba8}\u{25cf}%{F-} demo Fix The Parser"));
    assert!(out.contains("%{u#fab387}%{+u}"));
    assert!(out.contains(
        "switchboard focus boot\\:00000000000000000000000000000001\\:pid\\:42\\:start\\:100:}"
    ));
}

#[test]
fn should_escape_percent_when_title_contains_polybar_syntax() {
    let mut view = fixture();
    view["targets"][1]["project"] = json!("100% done");
    view["targets"][1]["cwd"] = json!("");
    let out = polybar(&view);
    assert!(out.contains("100%% done Now 2j"));
    assert!(!out.contains('\x1b'));
    assert!(!out.contains('\t'));
    assert!(!out.contains("100% done"));
}

#[test]
fn should_print_nothing_when_there_are_no_sessions() {
    assert_eq!(polybar(&json!({})), "");
    assert_eq!(pick(&json!({"targets": []})), "");
}

#[test]
fn should_print_four_tab_fields_per_session_when_picking() {
    let out = pick(&fixture());
    let lines: Vec<Vec<&str>> = out.lines().map(|l| l.split('\t').collect()).collect();
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|f| f.len() == 4));
    assert_eq!(
        lines[0][0],
        "boot:00000000000000000000000000000001:pid:42:start:100"
    );
    assert_eq!(lines[0][1], "demo Fix The Parser");
    assert_eq!(lines[0][2], "2");
    assert_eq!(lines[0][3], "/home/user/demo");
    assert_eq!(lines[1][2], "");
    assert_eq!(lines[1][3], "/home/user/other x");
}

#[test]
fn should_draw_one_line_per_session_when_watching() {
    let body = watch_body(&fixture());
    assert_eq!(body.lines().count(), 2);
    assert!(body.starts_with("* permission"));
    assert_eq!(watch_body(&json!({})), "no agents\n");
}

#[test]
fn should_strip_control_characters_when_watching_hostile_titles() {
    let body = watch_body(&fixture());
    assert!(!body.contains('\x1b'));
    assert!(!body.contains('\t'));
}

#[test]
fn should_title_case_task_and_drop_project_prefix_when_naming_sessions() {
    use switchboard::present::task_title;
    assert_eq!(task_title("widgets-1f", &["Widgets"]), "1f");
    assert_eq!(
        task_title("switchboard-fix-focus", &["switchboard"]),
        "Fix Focus"
    );
    assert_eq!(
        task_title("Digest downloads", &["Downloads"]),
        "Digest Downloads"
    );
    assert_eq!(
        task_title("one two three four five six", &[]),
        "One Two Three Four Five"
    );
    assert_eq!(task_title("my-app-thing", &["my", "my-app"]), "Thing");
    assert_eq!(task_title("switchboard", &["switchboard"]), "");
    assert_eq!(task_title("ÉCOLE été", &[]), "École Été");
    assert_eq!(task_title("--- ::: ", &[]), "");
}

fn suspended_view(flags: &[bool]) -> Value {
    let mut view = fixture();
    let template = view["targets"][0].clone();
    let rows: Vec<Value> = flags
        .iter()
        .map(|&s| {
            let mut row = template.clone();
            row["status"] = json!(3);
            row["status_name"] = json!("permission");
            row["suspended"] = json!(s);
            row
        })
        .collect();
    view["targets"] = json!(rows);
    view
}

#[test]
fn should_show_a_suspended_status_3_row_grey_when_rendering_polybar() {
    let out = polybar(&suspended_view(&[true]));
    assert!(out.contains("%{F#9399b2}\u{25cf}"), "{out}");
    assert!(!out.contains("#f38ba8"), "{out}");
    let out = polybar(&suspended_view(&[false]));
    assert!(out.contains("%{F#f38ba8}\u{25cf}"), "{out}");
}

#[test]
fn should_skip_suspended_rows_when_counting_the_bar_summary() {
    let bar = summary_of(&suspended_view(&[true, false]));
    assert_eq!(bar["text"], "2 agents · 0 working · 1 attention");
    assert_eq!(bar["class"], "attention");
    let bar = summary_of(&suspended_view(&[true, true]));
    assert_eq!(bar["text"], "2 agents · 0 working · 0 attention");
    assert_eq!(bar["class"], "normal");
}

#[test]
fn should_not_count_a_row_as_suspended_when_the_flag_is_not_a_boolean() {
    let mut view = suspended_view(&[false]);
    view["targets"][0]["suspended"] = json!("true");
    assert_eq!(summary_of(&view)["class"], "attention");
}

#[test]
fn should_show_suspended_instead_of_the_status_name_when_watching_a_suspended_row() {
    let body = watch_body(&suspended_view(&[true]));
    assert!(body.contains("suspended"), "{body}");
    assert!(!body.contains("permission"), "{body}");
}

#[test]
fn should_publish_a_boolean_suspended_flag_on_every_target_when_the_view_is_serialized() {
    use switchboard::{Harness, model::live::Target, process::ProcessKey};
    let target = |pid, suspended| Target {
        key: ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        }
        .into(),
        location: None,
        title: String::new(),
        project: String::new(),
        session: None,
        observed_at: 0,
        status: Status::Permission,
        suspended,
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
    };
    let view = LiveView {
        targets: vec![target(1, false), target(2, true)],
        ..Default::default()
    };
    let json = view.json();
    assert_eq!(json["targets"][0]["suspended"], false);
    assert_eq!(json["targets"][1]["suspended"], true);
    assert_eq!(json["targets"][1]["status"], 3);
    assert_eq!(json["targets"][1]["status_name"], "permission");
}
