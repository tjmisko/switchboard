use std::collections::HashMap;
use switchboard::{
    model::events::ToolCall,
    view::{MAX_WAITS_WINDOW_MS, Window},
    waits::{Inputs, summarize},
};

fn window() -> Window {
    Window {
        day: "test".into(),
        start: 0,
        end: 1_000_000,
    }
}

fn call(session: &str, writer: &str, id: &str, category: &str, start: i64, end: i64) -> ToolCall {
    ToolCall {
        session: session.into(),
        writer: writer.into(),
        id: id.into(),
        start,
        end,
        command: format!("cmd {id}"),
        description: String::new(),
        category: category.into(),
    }
}

fn projects(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(session, project)| (session.to_string(), project.to_string()))
        .collect()
}

#[test]
fn should_group_by_category_sorted_by_time_when_calls_differ() {
    let inputs = Inputs {
        calls: vec![
            call("s", "", "a", "ls", 0, 1_000),
            call("s", "", "b", "cargo test", 0, 5_000),
            call("t", "", "c", "cargo test", 10_000, 13_000),
        ],
        permission: Vec::new(),
        projects: projects(&[("s", "alpha"), ("t", "beta")]),
    };
    let data = summarize(&window(), &inputs);
    assert_eq!(data["total_ms"], 9_000);
    assert_eq!(data["categories"][0]["category"], "cargo test");
    assert_eq!(data["categories"][0]["ms"], 8_000);
    assert_eq!(data["categories"][0]["runs"], 2);
    assert_eq!(
        data["categories"][0]["projects"],
        serde_json::json!([{"project": "alpha", "ms": 5_000}, {"project": "beta", "ms": 3_000}])
    );
    assert_eq!(data["categories"][1]["category"], "ls");
    assert_eq!(data["window"]["start"], 0);
}

#[test]
fn should_keep_only_the_five_longest_when_a_category_has_more() {
    let calls = (0..8)
        .map(|n| {
            call(
                "s",
                "",
                &format!("c{n}"),
                "sleep",
                n * 100_000,
                n * 100_000 + (n + 1) * 1_000,
            )
        })
        .collect();
    let data = summarize(
        &window(),
        &Inputs {
            calls,
            ..Default::default()
        },
    );
    let longest = data["categories"][0]["longest"].as_array().unwrap();
    assert_eq!(longest.len(), 5);
    assert_eq!(longest[0]["ms"], 8_000);
    assert_eq!(longest[0]["command"], "cmd c7");
    assert_eq!(longest[4]["ms"], 4_000);
    assert_eq!(data["categories"][0]["runs"], 8);
}

#[test]
fn should_subtract_root_permission_time_when_the_call_waited_for_approval() {
    let inputs = Inputs {
        calls: vec![call("s", "", "a", "rm", 10_000, 50_000)],
        permission: vec![
            ("s".into(), "".into(), 20_000, 30_000),
            ("s".into(), "".into(), 25_000, 35_000),
        ],
        projects: HashMap::new(),
    };
    let data = summarize(&window(), &inputs);
    assert_eq!(data["total_ms"], 25_000);
    assert_eq!(data["categories"][0]["longest"][0]["ms"], 25_000);
}

#[test]
fn should_subtract_only_the_matching_writers_attention_when_subagents_run() {
    let inputs = Inputs {
        calls: vec![
            call("s", "kid", "a", "rm", 10_000, 50_000),
            call("s", "", "b", "rm", 10_000, 50_000),
        ],
        permission: vec![
            ("s".into(), "kid".into(), 0, 30_000),
            ("other".into(), "".into(), 0, 100_000),
        ],
        projects: HashMap::new(),
    };
    let data = summarize(&window(), &inputs);
    assert_eq!(data["total_ms"], 20_000 + 40_000);
}

#[test]
fn should_label_the_project_unknown_when_the_session_has_no_agent() {
    let inputs = Inputs {
        calls: vec![
            call("s", "", "a", "ls", 0, 1_000),
            call("t", "", "b", "ls", 0, 1_000),
        ],
        permission: Vec::new(),
        projects: projects(&[("t", "")]),
    };
    let data = summarize(&window(), &inputs);
    assert_eq!(
        data["categories"][0]["projects"],
        serde_json::json!([{"project": "(unknown)", "ms": 2_000}])
    );
}

#[test]
fn should_clip_calls_to_the_window_and_skip_calls_outside_it_when_summarizing() {
    let window = Window {
        day: "test".into(),
        start: 100_000,
        end: 200_000,
    };
    let inputs = Inputs {
        calls: vec![
            call("s", "", "a", "ls", 50_000, 150_000),
            call("s", "", "b", "ls", 150_000, 400_000),
            call("s", "", "c", "ls", 0, 100_000),
            call("s", "", "d", "ls", 300_000, 400_000),
        ],
        ..Default::default()
    };
    let data = summarize(&window, &inputs);
    assert_eq!(data["total_ms"], 50_000 + 50_000);
    assert_eq!(data["categories"][0]["runs"], 2);
}

#[test]
fn should_report_zero_when_there_are_no_calls() {
    let data = summarize(&window(), &Inputs::default());
    assert_eq!(data["total_ms"], 0);
    assert_eq!(data["categories"], serde_json::json!([]));
}

#[test]
fn should_reject_a_window_over_31_days_when_parsing_the_query() {
    let day = 24 * 60 * 60 * 1000;
    let parse = |days: i64| {
        Window::from_query_within(
            &format!("start=0&end={}", days * day),
            MAX_WAITS_WINDOW_MS,
            "too long",
        )
    };
    assert!(parse(31).is_ok());
    assert_eq!(parse(32).unwrap_err(), "too long");
}

#[test]
fn should_reject_a_backwards_window_and_garbage_when_parsing_the_query() {
    for query in [
        "start=10&end=5",
        "start=x&end=5",
        "",
        "start=-5&end=5",
        "day=2026-13-01",
    ] {
        assert!(
            Window::from_query_within(query, MAX_WAITS_WINDOW_MS, "too long").is_err(),
            "{query}"
        );
    }
}

#[test]
fn should_keep_the_four_day_limit_when_parsing_the_timeline_query() {
    let day = 24 * 60 * 60 * 1000;
    assert!(Window::from_query(&format!("start=0&end={}", 4 * day)).is_ok());
    assert!(Window::from_query(&format!("start=0&end={}", 5 * day)).is_err());
}
