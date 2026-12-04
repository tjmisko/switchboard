use serde_json::{Value, json};
use switchboard::{
    bar::palette,
    model::status::{Status, Tone},
    present::Feed,
};

fn view(rows: &[(u8, bool)]) -> Value {
    let targets: Vec<Value> = rows
        .iter()
        .map(|(status, suspended)| json!({"status": status, "suspended": suspended, "title": "t", "project": "p"}))
        .collect();
    json!({"targets": targets})
}

fn bar(view: &Value) -> Value {
    serde_json::from_str(&switchboard::bar::format::summary::bar(&Feed::from_json(
        view,
    )))
    .unwrap()
}

#[test]
fn should_map_every_status_to_its_wire_number_and_back_when_converting() {
    let numbers: Vec<u8> = Status::ALL.iter().map(|status| *status as u8).collect();
    assert_eq!(numbers, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
    for status in Status::ALL {
        assert_eq!(Status::from_u8(status as u8), status);
        assert_eq!(Status::from_name(status.name()), status);
    }
}

#[test]
fn should_read_an_out_of_range_number_as_unknown_when_converting() {
    for number in [9u8, 10, 100, 255] {
        assert_eq!(Status::from_u8(number), Status::Unknown);
    }
    assert_eq!(Status::from_json(&json!(256)), Status::Unknown);
    assert_eq!(Status::from_json(&json!("3")), Status::Unknown);
    assert_eq!(Status::from_json(&Value::Null), Status::Unknown);
}

#[test]
fn should_count_delegating_as_working_when_summarising_the_bar() {
    let bar = bar(&view(&[(1, false), (4, false), (2, false)]));
    assert_eq!(bar["text"], "3 agents · 2 working · 0 attention");
}

#[test]
fn should_leave_suspended_rows_out_of_the_working_and_attention_counts_when_summarising_the_bar() {
    let bar = bar(&view(&[(1, true), (4, true), (3, true), (5, false)]));
    assert_eq!(bar["text"], "4 agents · 0 working · 0 attention");
    assert_eq!(bar["class"], "normal");
}

#[test]
fn should_name_waiting_and_count_it_as_working_when_converting() {
    assert_eq!(Status::Waiting.name(), "waiting");
    assert_eq!(Status::from_name("waiting"), Status::Waiting);
    assert!(Status::Waiting.is_working());
}

#[test]
fn should_name_scheduled_and_not_count_it_as_working_when_converting() {
    assert_eq!(Status::Scheduled as u8, 8);
    assert_eq!(Status::Scheduled.name(), "scheduled");
    assert_eq!(Status::from_name("scheduled"), Status::Scheduled);
    assert!(!Status::Scheduled.is_working());
}

#[test]
fn should_count_waiting_but_not_scheduled_as_working_when_summarising_the_bar() {
    let bar = bar(&view(&[(1, false), (7, false), (8, false)]));
    assert_eq!(bar["text"], "3 agents · 2 working · 0 attention");
}

#[test]
fn should_map_every_status_to_its_tone_when_presenting() {
    let tones: Vec<(Status, Tone)> = Status::ALL
        .iter()
        .map(|status| (*status, status.tone()))
        .collect();
    assert_eq!(
        tones,
        [
            (Status::Unknown, Tone::Muted),
            (Status::Working, Tone::Working),
            (Status::Idle, Tone::Idle),
            (Status::Permission, Tone::Attention),
            (Status::Delegating, Tone::Working),
            (Status::Suspended, Tone::Muted),
            (Status::Limited, Tone::Idle),
            (Status::Waiting, Tone::Working),
            (Status::Scheduled, Tone::Idle),
        ]
    );
}

#[test]
fn should_count_exactly_the_working_tone_as_working_when_converting() {
    for status in Status::ALL {
        assert_eq!(
            status.is_working(),
            status.tone() == Tone::Working,
            "{status:?}"
        );
    }
}

#[test]
fn should_take_the_colour_from_the_tone_when_presenting() {
    let colours: Vec<&str> = [
        Status::Working,
        Status::Idle,
        Status::Permission,
        Status::Unknown,
    ]
    .into_iter()
    .map(palette::colour)
    .collect();
    assert_eq!(colours, ["#a6e3a1", "#f9e2af", "#f38ba8", "#9399b2"]);
    assert_eq!(
        palette::colour(Status::Waiting),
        palette::colour(Status::Working)
    );
    assert_eq!(
        palette::colour(Status::Scheduled),
        palette::colour(Status::Idle)
    );
}

#[test]
fn should_keep_the_existing_css_class_names_when_naming_tones() {
    let classes: Vec<&str> = [Tone::Working, Tone::Idle, Tone::Attention, Tone::Muted]
        .iter()
        .map(|tone| tone.class())
        .collect();
    assert_eq!(classes, ["working", "idle", "permission", "unknown"]);
}
