use switchboard::{process::ProcessKey, waybar};
use serde_json::json;

#[test]
fn native_frame_preserves_stable_identity_status_focus_and_escaping() {
    let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task <&>\n[display]", "project":"pro <&>\n[display]", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":3, "focused":true, "tty":1, "observed_at":0, "children":2}]});
    let owner = ProcessKey {
        pid: 100,
        starttime: 20,
        boot: 1,
    };
    let out = waybar::presentation(
        &view,
        &json!({"projects":{"/tmp/project":{"canonical":"pr","full":"Project"}}}),
        "circles",
        true,
        true,
        owner,
        120000,
    );
    assert_eq!(
        out.frame["sessions"][0]["focus_selector"],
        "boot:00000000000000000000000000000001:pid:42:start:100"
    );
    assert_eq!(
        out.frame["sessions"][0]["classes"],
        json!(["permission", "focused"])
    );
    assert!(out.ini.contains("pro\\s&lt;&amp;&gt;\\n[display]"));
    assert!(out.ini.contains("Task\\sDisplay"));
    assert_eq!(out.ini.matches("\n[display]\n").count(), 0);
    assert_eq!(out.slots.len(), 10);
    assert_eq!(out.slots[1]["class"], json!(["empty"]));
    let down = waybar::presentation(&view, &json!({}), "circles", false, true, owner, 120000);
    assert_eq!(down.frame["sessions"], json!([]));
    assert_eq!(down.slots[0]["text"], "");
}

#[test]
fn fitting_is_stable_unicode_safe_and_keeps_short_labels() {
    let labels = vec![
        "短名".into(),
        "a-long-project-and-session-name".into(),
        "another-long-project-and-session-name".into(),
    ];
    let fitted = waybar::fit(&labels, 240.);
    assert_eq!(fitted[0], "短名");
    assert!(fitted[1].ends_with('…'));
    assert!(fitted[2].ends_with('…'));
    assert_eq!(waybar::fit(&labels, 240.), fitted);
    assert_eq!(waybar::fit(&labels, 10000.), labels);
}

#[test]
fn should_pluralize_children_only_when_count_is_not_one() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    for (n, text) in [(0, "· 0 children<"), (1, "· 1 child<"), (2, "· 2 children<")] {
        let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
            "title":"t", "project":"p", "agent":"claude", "cwd":"/tmp/p", "status":1, "tty":1,
            "observed_at":0, "children":n}]});
        let out = waybar::presentation(&view, &json!({}), "chips", true, true, owner, 0);
        assert!(out.frame["sessions"][0]["tooltip_markup"].as_str().unwrap().contains(text), "{n}");
    }
}

#[test]
fn should_render_the_suspended_class_and_grey_tooltip_when_a_live_row_has_status_5() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task", "project":"pro", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":5, "tty":1, "observed_at":0, "children":0}]});
    let out = waybar::presentation(&view, &json!({}), "circles", true, true, owner, 120000);
    assert_eq!(out.frame["sessions"][0]["classes"], json!(["suspended"]));
    let rendered = format!("{} {}", out.frame, out.slots.iter().map(|s| s.to_string()).collect::<String>());
    let seen = rendered.contains("#9399b2'>● suspended") || out.ini.contains("#9399b2'>● suspended");
    assert!(seen, "{rendered}");
}
