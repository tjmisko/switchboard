use serde_json::Value;
use switchboard::{
    children::Closed,
    process::ProcessKey,
    settled::{AgentRow, ClosedAttention, RunRow},
    stored::Stored,
    view::{History, Window, envelope_stored},
};

const T: i64 = 1_700_000_000_000;

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 1,
        boot: 1,
    }
}

fn lane(stored: &mut Stored, pid: i32, session: &str, runs: &[(i64, i64)]) {
    stored.agents.push(AgentRow {
        key: key(pid).into(),
        harness: "claude".into(),
        project: "project".into(),
        title: "claude".into(),
        session: Some(session.into()),
        observed_at: T + runs[0].0,
        ended_at: None,
        cwd: None,
        parent: None,
    });
    for (start, end) in runs {
        stored.runs.push(RunRow {
            key: key(pid).into(),
            session: session.into(),
            start: T + start,
            end: T + end,
            status: 1,
        });
    }
}

fn child(stored: &mut Stored, session: &str, id: &str, start: i64) {
    stored.children.push(Closed {
        session: session.into(),
        id: id.into(),
        label: "subagent".into(),
        start: T + start,
        end: T + start + 10,
        suspect: false,
        kind: switchboard::model::events::ChildKind::Plain,
    });
}

fn attention(stored: &mut Stored, session: &str, id: &str, start: i64) {
    stored.attention.push(ClosedAttention {
        session: session.into(),
        id: id.into(),
        start: T + start,
        end: T + start + 10,
        user_input: false,
        placeholder: false,
    });
}

fn draw(stored: &Stored) -> Value {
    let history = History {
        version: 1,
        generated_at: T + 100_000,
        agents: Vec::new(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    envelope_stored(history, &Window::utc(T, T + 100_000).unwrap(), stored)
}

fn kids(data: &Value, pid: i32) -> Vec<String> {
    let lane = data["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|lane| lane["pid"] == pid)
        .unwrap();
    lane["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| child["id"].as_str().unwrap().to_string())
        .collect()
}

fn two_lanes() -> Stored {
    let mut stored = Stored::default();
    lane(&mut stored, 1, "s", &[(0, 1_000)]);
    lane(&mut stored, 2, "s", &[(5_000, 6_000)]);
    stored
}

#[test]
fn should_draw_a_stored_subagent_on_only_the_lane_whose_run_covers_its_start_when_a_session_has_two_lanes()
 {
    let mut stored = two_lanes();
    child(&mut stored, "s", "a", 500);
    child(&mut stored, "s", "b", 5_500);
    let data = draw(&stored);
    assert_eq!(kids(&data, 1), vec!["a"]);
    assert_eq!(kids(&data, 2), vec!["b"]);
}

#[test]
fn should_give_a_stored_subagent_to_the_nearest_lane_when_no_lane_s_run_covers_its_start() {
    let mut stored = two_lanes();
    child(&mut stored, "s", "near-first", 2_000);
    child(&mut stored, "s", "near-second", 4_000);
    child(&mut stored, "s", "before-all", -50_000);
    let data = draw(&stored);
    assert_eq!(kids(&data, 1), vec!["before-all", "near-first"]);
    assert_eq!(kids(&data, 2), vec!["near-second"]);
}

#[test]
fn should_keep_every_stored_subagent_on_the_lane_when_a_session_has_only_one_lane() {
    let mut stored = Stored::default();
    lane(&mut stored, 1, "s", &[(0, 1_000)]);
    child(&mut stored, "s", "a", 500);
    child(&mut stored, "s", "b", 50_000);
    let data = draw(&stored);
    assert_eq!(kids(&data, 1), vec!["a", "b"]);
}

#[test]
fn should_attach_stored_child_attention_to_the_same_single_lane_when_a_session_has_two_lanes() {
    let mut stored = two_lanes();
    child(&mut stored, "s", "a", 500);
    attention(&mut stored, "s", "a", 500);
    attention(&mut stored, "s", "b", 5_500);
    let data = draw(&stored);
    assert_eq!(kids(&data, 1), vec!["a"]);
    assert_eq!(
        data["lanes"][0]["children"][0]["attention"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(kids(&data, 2), vec!["b"]);
}

#[test]
fn should_pick_the_latest_starting_covering_run_when_two_lanes_of_a_session_overlap_at_the_subagent_s_start()
 {
    let mut stored = Stored::default();
    lane(&mut stored, 1, "s", &[(0, 10_000)]);
    lane(&mut stored, 2, "s", &[(4_000, 10_000)]);
    child(&mut stored, "s", "a", 5_000);
    child(&mut stored, "s", "b", 2_000);
    let data = draw(&stored);
    assert_eq!(kids(&data, 1), vec!["b"]);
    assert_eq!(kids(&data, 2), vec!["a"]);
}

#[test]
fn should_give_a_stored_subagent_to_the_smallest_process_key_when_lanes_tie() {
    let mut stored = Stored::default();
    lane(&mut stored, 7, "s", &[(0, 10_000)]);
    lane(&mut stored, 3, "s", &[(0, 10_000)]);
    child(&mut stored, "s", "a", 5_000);
    let data = draw(&stored);
    assert_eq!(kids(&data, 3), vec!["a"]);
    assert!(kids(&data, 7).is_empty());

    let mut stored = Stored::default();
    lane(&mut stored, 7, "s", &[(0, 1_000)]);
    lane(&mut stored, 3, "s", &[(3_000, 4_000)]);
    child(&mut stored, "s", "mid", 2_000);
    let data = draw(&stored);
    assert_eq!(kids(&data, 3), vec!["mid"]);
    assert!(kids(&data, 7).is_empty());
}
