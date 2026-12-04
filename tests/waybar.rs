use serde_json::{Value, json};
use switchboard::present::{self, Feed, Projects};

fn render(view: &Value, projects: Projects, connected: bool, now: i64) -> Vec<Value> {
    let feed = Feed::from_json(view);
    let cells = if connected {
        present::cells(&feed, &projects, now)
    } else {
        Vec::new()
    };
    switchboard::bar::format::waybar::slots(&cells, 1400.)
        .iter()
        .map(|slot| serde_json::from_str(slot).unwrap())
        .collect()
}

fn tooltip(slot: &Value) -> &str {
    slot["tooltip"].as_str().unwrap()
}

#[test]
fn should_keep_the_selector_status_focus_and_escaping_when_drawing_slots() {
    let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task <&>\n[display]", "project":"pro <&>\n[display]", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":3, "focused":true, "tty":1, "observed_at":0, "children":2}]});
    let projects = Projects::from_json(
        json!({"projects":{"/tmp/project":{"canonical":"pr","full":"Project"}}}),
    );
    let slots = render(&view, projects, true, 120000);
    assert_eq!(
        slots[0]["selector"],
        "boot:00000000000000000000000000000001:pid:42:start:100"
    );
    assert_eq!(slots[0]["class"], json!(["permission", "focused"]));
    assert!(tooltip(&slots[0]).contains("&lt;&amp;&gt;"), "{}", slots[0]);
    assert!(!slots[0].to_string().contains("<&>"), "{}", slots[0]);
    assert_eq!(slots.len(), 10);
    assert_eq!(slots[1]["class"], json!(["empty"]));
    let down = render(&view, Projects::default(), false, 120000);
    assert_eq!(down[0]["text"], "");
}

#[test]
fn fitting_is_stable_unicode_safe_and_keeps_short_labels() {
    let labels = vec![
        "短名".into(),
        "a-long-project-and-session-name".into(),
        "another-long-project-and-session-name".into(),
    ];
    let fitted = present::fit(&labels, 240.);
    assert_eq!(fitted[0], "短名");
    assert!(fitted[1].ends_with('…'));
    assert!(fitted[2].ends_with('…'));
    assert_eq!(present::fit(&labels, 240.), fitted);
    assert_eq!(present::fit(&labels, 10000.), labels);
}

#[test]
fn should_pluralize_children_only_when_count_is_not_one() {
    for (n, text) in [
        (0, "· 0 children<"),
        (1, "· 1 child<"),
        (2, "· 2 children<"),
    ] {
        let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
            "title":"t", "project":"p", "agent":"claude", "cwd":"/tmp/p", "status":1, "tty":1,
            "observed_at":0, "children":n}]});
        let slots = render(&view, Projects::default(), true, 0);
        assert!(tooltip(&slots[0]).contains(text), "{n}");
    }
}

#[test]
fn should_render_the_suspended_class_and_grey_tooltip_when_a_live_row_has_status_5() {
    let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task", "project":"pro", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":5, "tty":1, "observed_at":0, "children":0}]});
    let slots = render(&view, Projects::default(), true, 120000);
    assert_eq!(slots[0]["class"], json!(["unknown", "suspended"]));
    assert!(
        tooltip(&slots[0]).contains("#9399b2'>● suspended"),
        "{}",
        slots[0]
    );
}

fn suspended_row(status: u64, extra: Value) -> Value {
    let mut row = json!({"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task", "project":"pro", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":status, "tty":1, "observed_at":0, "children":0, "suspended":true});
    for (k, v) in extra.as_object().unwrap() {
        row[k] = v.clone();
    }
    row
}

#[test]
fn should_keep_the_status_colour_and_hide_the_age_when_a_permission_row_is_suspended() {
    let view = json!({"targets":[suspended_row(3, json!({}))]});
    let slots = render(&view, Projects::default(), true, 120000);
    assert_eq!(slots[0]["class"], json!(["permission", "suspended"]));
    let markup = tooltip(&slots[0]);
    assert!(
        markup.contains("#f38ba8'>● permission · suspended"),
        "{markup}"
    );
    assert!(!markup.contains("permission · 2m"), "{markup}");
}

#[test]
fn should_list_every_class_in_order_when_a_delegating_focused_row_is_suspended() {
    let view = json!({"targets":[suspended_row(4, json!({"focused":true}))]});
    let slots = render(&view, Projects::default(), true, 0);
    assert_eq!(
        slots[0]["class"],
        json!(["working", "delegating", "focused", "suspended"])
    );
}

#[test]
fn should_not_add_the_suspended_class_when_the_flag_is_not_a_boolean() {
    for flag in [json!("true"), json!(1), json!(null)] {
        let view = json!({"targets":[suspended_row(3, json!({"suspended": flag}))]});
        let slots = render(&view, Projects::default(), true, 0);
        assert_eq!(slots[0]["class"], json!(["permission"]));
    }
}

#[test]
fn should_not_duplicate_the_suspended_class_when_a_legacy_status_5_row_carries_the_flag() {
    let view = json!({"targets":[suspended_row(5, json!({}))]});
    let slots = render(&view, Projects::default(), true, 0);
    assert_eq!(slots[0]["class"], json!(["unknown", "suspended"]));
}

fn row(status: u64) -> Value {
    json!({"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task", "project":"pro", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":status, "tty":1, "observed_at":0, "children":0})
}

#[test]
fn should_publish_the_tone_class_then_the_status_when_they_differ() {
    for (status, classes, colour) in [
        (1, json!(["working"]), "#a6e3a1"),
        (4, json!(["working", "delegating"]), "#a6e3a1"),
        (7, json!(["working", "waiting"]), "#a6e3a1"),
        (2, json!(["idle"]), "#f9e2af"),
        (8, json!(["idle", "scheduled"]), "#f9e2af"),
        (3, json!(["permission"]), "#f38ba8"),
        (0, json!(["unknown"]), "#9399b2"),
        (6, json!(["idle", "limited"]), "#f9e2af"),
    ] {
        let slots = render(
            &json!({"targets":[row(status)]}),
            Projects::default(),
            true,
            0,
        );
        assert_eq!(slots[0]["class"], classes, "{status}");
        assert_eq!(slots[0]["alt"], classes[0], "{status}");
        let name = classes
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .as_str()
            .unwrap();
        let markup = tooltip(&slots[0]);
        assert!(markup.contains(&format!("{colour}'>● {name}")), "{markup}");
    }
}

#[test]
fn should_name_the_detailed_status_in_the_tooltip_when_a_row_is_waiting_or_scheduled() {
    for (status, name) in [(7, "waiting"), (8, "scheduled")] {
        let slots = render(
            &json!({"targets":[row(status)]}),
            Projects::default(),
            true,
            0,
        );
        assert!(
            tooltip(&slots[0]).contains(&format!("● {name}")),
            "{}",
            slots[0]
        );
    }
}
