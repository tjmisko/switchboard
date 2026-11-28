use switchboard::{
    present::{self, Feed},
    model::status::Status,
};
use serde_json::{Value, json};

fn view(rows: &[(u8, bool)]) -> Value {
    let targets: Vec<Value> = rows
        .iter()
        .map(|(status, suspended)| json!({"status": status, "suspended": suspended, "title": "t", "project": "p"}))
        .collect();
    json!({"targets": targets})
}

fn bar(view: &Value) -> Value {
    serde_json::from_str(&present::summary::bar(&Feed::from_json(view))).unwrap()
}

#[test]
fn should_map_every_status_to_its_wire_number_and_back_when_converting() {
    let numbers: Vec<u8> = Status::ALL.iter().map(|status| *status as u8).collect();
    assert_eq!(numbers, [0, 1, 2, 3, 4, 5, 6, 7]);
    for status in Status::ALL {
        assert_eq!(Status::from_u8(status as u8), status);
        assert_eq!(Status::from_name(status.name()), status);
    }
}

#[test]
fn should_read_an_out_of_range_number_as_unknown_when_converting() {
    for number in [8u8, 9, 100, 255] {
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
fn should_name_waiting_and_not_count_it_as_working_when_converting() {
    assert_eq!(Status::Waiting.name(), "waiting");
    assert_eq!(Status::from_name("waiting"), Status::Waiting);
    assert!(!Status::Waiting.is_working());
}

#[test]
fn should_not_count_waiting_as_working_when_summarising_the_bar() {
    let bar = bar(&view(&[(1, false), (7, false)]));
    assert_eq!(bar["text"], "2 agents · 1 working · 0 attention");
}
