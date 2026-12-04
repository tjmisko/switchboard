use switchboard::{
    present::{self, Feed, Projects},
    process::ProcessKey,
};
use serde_json::{Value, json};

struct Out {
    frame: Value,
    ini: String,
    slots: Vec<Value>,
}

fn render(view: &Value, projects: Projects, mode: &str, connected: bool, owner: ProcessKey, now: i64) -> Out {
    let feed = Feed::from_json(view);
    let cells = if connected { present::cells(&feed, &projects, now) } else { Vec::new() };
    Out {
        frame: serde_json::from_str(&switchboard::bar::format::waybar::frame(&cells, mode, connected, true, owner)).unwrap(),
        ini: switchboard::bar::format::waybar::circles(&cells, mode, connected, true, owner),
        slots: switchboard::bar::format::waybar::slots(&cells, 1400.)
            .iter()
            .map(|slot| serde_json::from_str(slot).unwrap())
            .collect(),
    }
}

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
    let projects = Projects::from_json(json!({"projects":{"/tmp/project":{"canonical":"pr","full":"Project"}}}));
    let out = render(&view, projects, "circles", true, owner, 120000);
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
    let down = render(&view, Projects::default(), "circles", false, owner, 120000);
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
    let fitted = present::fit(&labels, 240.);
    assert_eq!(fitted[0], "短名");
    assert!(fitted[1].ends_with('…'));
    assert!(fitted[2].ends_with('…'));
    assert_eq!(present::fit(&labels, 240.), fitted);
    assert_eq!(present::fit(&labels, 10000.), labels);
}

#[test]
fn should_pluralize_children_only_when_count_is_not_one() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    for (n, text) in [(0, "· 0 children<"), (1, "· 1 child<"), (2, "· 2 children<")] {
        let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
            "title":"t", "project":"p", "agent":"claude", "cwd":"/tmp/p", "status":1, "tty":1,
            "observed_at":0, "children":n}]});
        let out = render(&view, Projects::default(), "chips", true, owner, 0);
        assert!(out.frame["sessions"][0]["tooltip_markup"].as_str().unwrap().contains(text), "{n}");
    }
}

#[test]
fn should_render_the_suspended_class_and_grey_tooltip_when_a_live_row_has_status_5() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task", "project":"pro", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":5, "tty":1, "observed_at":0, "children":0}]});
    let out = render(&view, Projects::default(), "circles", true, owner, 120000);
    assert_eq!(out.frame["sessions"][0]["classes"], json!(["unknown", "suspended"]));
    let rendered = format!("{} {}", out.frame, out.slots.iter().map(|s| s.to_string()).collect::<String>());
    let seen = rendered.contains("#9399b2'>● suspended") || out.ini.contains("#9399b2'>● suspended");
    assert!(seen, "{rendered}");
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
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    let view = json!({"targets":[suspended_row(3, json!({}))]});
    let out = render(&view, Projects::default(), "circles", true, owner, 120000);
    let session = &out.frame["sessions"][0];
    assert_eq!(session["classes"], json!(["permission", "suspended"]));
    assert_eq!(session["suspended"], true);
    let markup = session["tooltip_markup"].as_str().unwrap();
    assert!(markup.contains("#f38ba8'>● permission · suspended"), "{markup}");
    assert!(!markup.contains("permission · 2m"), "{markup}");
    assert_eq!(session["tooltip"], "pro Task\npermission · suspended");
    assert!(out.ini.contains("classes=permission;suspended;"), "{}", out.ini);
}

#[test]
fn should_list_every_class_in_order_when_a_delegating_focused_row_is_suspended() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    let view = json!({"targets":[suspended_row(4, json!({"focused":true}))]});
    let out = render(&view, Projects::default(), "circles", true, owner, 0);
    assert_eq!(
        out.frame["sessions"][0]["classes"],
        json!(["working", "delegating", "focused", "suspended"])
    );
}

#[test]
fn should_not_add_the_suspended_class_when_the_flag_is_not_a_boolean() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    for flag in [json!("true"), json!(1), json!(null)] {
        let view = json!({"targets":[suspended_row(3, json!({"suspended": flag}))]});
        let out = render(&view, Projects::default(), "circles", true, owner, 0);
        assert_eq!(out.frame["sessions"][0]["classes"], json!(["permission"]));
        assert_eq!(out.frame["sessions"][0]["suspended"], false);
    }
}

#[test]
fn should_not_duplicate_the_suspended_class_when_a_legacy_status_5_row_carries_the_flag() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    let view = json!({"targets":[suspended_row(5, json!({}))]});
    let out = render(&view, Projects::default(), "circles", true, owner, 0);
    assert_eq!(out.frame["sessions"][0]["classes"], json!(["unknown", "suspended"]));
}

fn row(status: u64) -> Value {
    json!({"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task", "project":"pro", "agent":"claude", "cwd":"/tmp/elsewhere",
        "status":status, "tty":1, "observed_at":0, "children":0})
}

#[test]
fn should_publish_the_tone_class_then_the_status_when_they_differ() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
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
        let out = render(&json!({"targets":[row(status)]}), Projects::default(), "circles", true, owner, 0);
        let session = &out.frame["sessions"][0];
        assert_eq!(session["classes"], classes, "{status}");
        assert_eq!(out.slots[0]["alt"], classes[0], "{status}");
        let markup = session["tooltip_markup"].as_str().unwrap();
        assert!(markup.contains(&format!("{colour}'>● {}", session["status"].as_str().unwrap())), "{markup}");
    }
}

#[test]
fn should_name_the_detailed_status_in_the_tooltip_when_a_row_is_waiting_or_scheduled() {
    let owner = ProcessKey { pid: 100, starttime: 20, boot: 1 };
    for (status, name) in [(7, "waiting"), (8, "scheduled")] {
        let out = render(&json!({"targets":[row(status)]}), Projects::default(), "circles", true, owner, 0);
        assert_eq!(out.frame["sessions"][0]["status"], name);
        assert!(out.frame["sessions"][0]["tooltip"].as_str().unwrap().contains(name), "{}", out.frame);
    }
}

mod common;

#[test]
fn should_write_ready_without_errors_when_writers_run_concurrently() {
    let dir = common::scratch_dir(format!("switchboard-ready-{}", std::process::id()));
    let path = dir.join("waybar.ready");
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let path = path.clone();
            std::thread::spawn(move || {
                for _ in 0..200 {
                    switchboard::waybar::write_ready(&path, b"42 100\n").unwrap();
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "42 100\n");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}
