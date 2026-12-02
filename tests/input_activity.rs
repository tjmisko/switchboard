#![cfg(feature = "attention")]
mod common;

use serde_json::{Value, json};
use switchboard::{
    stored::Stored,
    view::{History, INPUT_IDLE_AFTER_MS, Window, envelope_stored, input_activity},
};

const SECOND: i64 = 1_000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;

fn window(start: i64, end: i64) -> Window {
    Window {
        day: "test".into(),
        start,
        end,
    }
}

fn history(generated_at: i64, activity: Vec<(i64, bool)>) -> History {
    History {
        version: 1,
        generated_at,
        agents: Vec::new(),
        usage: Vec::new(),
        activity,
        focus: Vec::new(),
    }
}

fn temp_db(name: &str) -> rusqlite::Connection {
    let dir = common::scratch(format!(
        "switchboard-input-activity-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    switchboard::history::open(&dir.join("history.sqlite")).unwrap()
}

fn insert(conn: &rusqlite::Connection, table: &str, edges: &[(i64, bool)]) {
    for (at, active) in edges {
        conn.execute(
            &format!("INSERT INTO {table} (at, active) VALUES (?1, ?2)"),
            rusqlite::params![at, active],
        )
        .unwrap();
    }
}

fn activity(
    conn: &rusqlite::Connection,
    window: &Window,
    now: i64,
    live: Vec<(i64, bool)>,
) -> Value {
    let stored = switchboard::history::read_stored(conn, window.start, window.end).unwrap();
    envelope_stored(history(now, live), window, &stored)["activity"].clone()
}

fn wall_now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[test]
fn should_mark_idle_sixty_seconds_after_the_last_input_when_the_gap_is_at_least_a_minute() {
    let edges = [
        (0, true),
        (10 * SECOND, false),
        (10 * SECOND + MINUTE, true),
    ];
    assert_eq!(
        input_activity(&edges, HOUR),
        vec![
            (0, true),
            (10 * SECOND + MINUTE, false),
            (10 * SECOND + MINUTE, true)
        ]
    );
    let edges = [(0, true), (10 * SECOND, false), (5 * MINUTE, true)];
    assert_eq!(
        input_activity(&edges, HOUR),
        vec![(0, true), (10 * SECOND + MINUTE, false), (5 * MINUTE, true)]
    );
}

#[test]
fn should_merge_short_input_gaps_into_one_active_span_when_each_is_under_a_minute() {
    let edges = [
        (0, true),
        (10 * SECOND, false),
        (30 * SECOND, true),
        (40 * SECOND, false),
        (99 * SECOND, true),
    ];
    assert_eq!(input_activity(&edges, HOUR), vec![(0, true)]);
}

#[test]
fn should_count_the_last_input_as_active_when_the_first_edge_is_idle() {
    assert_eq!(
        input_activity(&[(0, false), (5 * MINUTE, true)], HOUR),
        vec![(0, true), (MINUTE, false), (5 * MINUTE, true)]
    );
}

#[test]
fn should_keep_the_tail_active_when_the_last_input_is_under_a_minute_old() {
    assert_eq!(
        input_activity(&[(0, true), (HOUR, false)], HOUR + 59 * SECOND),
        vec![(0, true)]
    );
}

#[test]
fn should_close_the_tail_into_idle_when_the_last_input_is_a_minute_old() {
    assert_eq!(
        input_activity(&[(0, true), (HOUR, false)], HOUR + MINUTE),
        vec![(0, true), (HOUR + INPUT_IDLE_AFTER_MS, false)]
    );
}

#[test]
fn should_ignore_a_repeated_idle_edge_when_the_operator_is_already_idle() {
    assert_eq!(
        input_activity(&[(0, true), (10 * SECOND, false), (HOUR, false)], 2 * HOUR),
        vec![(0, true), (10 * SECOND + MINUTE, false)]
    );
}

#[test]
fn should_return_nothing_when_there_are_no_input_edges() {
    assert!(input_activity(&[], HOUR).is_empty());
}

#[test]
fn should_draw_idle_bands_from_input_edges_when_the_stored_day_has_them() {
    let conn = temp_db("bands");
    let w = window(HOUR, 3 * HOUR);
    insert(
        &conn,
        "input_edges",
        &[
            (HOUR + MINUTE, true),
            (HOUR + 2 * MINUTE, false),
            (HOUR + 2 * MINUTE + 30 * SECOND, true),
            (HOUR + 10 * MINUTE, false),
            (2 * HOUR, true),
        ],
    );
    assert_eq!(
        activity(&conn, &w, 4 * HOUR, Vec::new()),
        json!([
            [MINUTE, 10 * MINUTE, 1],
            [11 * MINUTE, 2 * HOUR - (HOUR + 11 * MINUTE), 0],
            [HOUR, HOUR, 1]
        ])
    );
}

#[test]
fn should_carry_idle_into_the_window_when_input_stopped_before_it_started() {
    let conn = temp_db("carry-idle");
    let w = window(HOUR, 3 * HOUR);
    insert(
        &conn,
        "input_edges",
        &[
            (10 * MINUTE, true),
            (20 * MINUTE, false),
            (HOUR + 30 * MINUTE, true),
        ],
    );
    assert_eq!(
        activity(&conn, &w, 4 * HOUR, Vec::new()),
        json!([[0, 30 * MINUTE, 0], [30 * MINUTE, HOUR + 30 * MINUTE, 1]])
    );
}

#[test]
fn should_carry_active_into_the_window_when_the_last_input_was_under_a_minute_before_it() {
    let conn = temp_db("carry-active");
    let w = window(HOUR, 3 * HOUR);
    insert(
        &conn,
        "input_edges",
        &[(HOUR - 30 * SECOND, false), (2 * HOUR, true)],
    );
    assert_eq!(
        activity(&conn, &w, 4 * HOUR, Vec::new()),
        json!([
            [0, 30 * SECOND, 1],
            [30 * SECOND, HOUR - 30 * SECOND, 0],
            [HOUR, HOUR, 1]
        ])
    );
}

#[test]
fn should_use_the_first_edge_after_the_window_when_it_ends_the_last_gap() {
    let conn = temp_db("after");
    let w = window(HOUR, 2 * HOUR);
    insert(
        &conn,
        "input_edges",
        &[
            (2 * HOUR - 30 * SECOND, false),
            (2 * HOUR + 10 * SECOND, true),
        ],
    );
    assert_eq!(
        activity(&conn, &w, 4 * HOUR, Vec::new()),
        json!([[HOUR - 30 * SECOND, 30 * SECOND, 1]])
    );
}

#[test]
fn should_leave_the_tail_open_and_active_when_the_last_input_is_recent() {
    let conn = temp_db("tail-active");
    let now = wall_now();
    let w = window(now - HOUR, now + HOUR);
    insert(
        &conn,
        "input_edges",
        &[(now - 10 * MINUTE, true), (now - 10 * SECOND, false)],
    );
    assert_eq!(
        activity(&conn, &w, now, Vec::new()),
        json!([[50 * MINUTE, null, 1]])
    );
}

#[test]
fn should_leave_the_tail_open_and_idle_when_input_stopped_over_a_minute_ago() {
    let conn = temp_db("tail-idle");
    let now = wall_now();
    let w = window(now - HOUR, now + HOUR);
    insert(
        &conn,
        "input_edges",
        &[(now - 10 * MINUTE, true), (now - 5 * MINUTE, false)],
    );
    assert_eq!(
        activity(&conn, &w, now, Vec::new()),
        json!([[50 * MINUTE, 6 * MINUTE, 1], [56 * MINUTE, null, 0]])
    );
}

#[test]
fn should_close_the_tail_with_the_wall_clock_when_the_board_time_is_stale() {
    let conn = temp_db("stale");
    let now = wall_now();
    let w = window(now - HOUR, now + HOUR);
    insert(
        &conn,
        "input_edges",
        &[(now - 10 * MINUTE, true), (now - 5 * MINUTE, false)],
    );
    assert_eq!(
        activity(&conn, &w, now - 5 * MINUTE, Vec::new()),
        json!([[50 * MINUTE, 6 * MINUTE, 1], [56 * MINUTE, null, 0]])
    );
}

#[test]
fn should_fall_back_to_activity_edges_when_input_edges_are_absent() {
    let conn = temp_db("fallback");
    let w = window(HOUR, 3 * HOUR);
    insert(
        &conn,
        "activity_edges",
        &[(HOUR + MINUTE, true), (HOUR + 2 * MINUTE, false)],
    );
    assert_eq!(
        activity(&conn, &w, 4 * HOUR, Vec::new()),
        json!([[MINUTE, MINUTE, 1], [2 * MINUTE, 2 * HOUR - 2 * MINUTE, 0]])
    );
}

#[test]
fn should_fall_back_to_activity_edges_when_input_edges_only_start_after_the_window() {
    let conn = temp_db("later");
    let w = window(HOUR, 3 * HOUR);
    insert(
        &conn,
        "activity_edges",
        &[(HOUR + MINUTE, true), (HOUR + 2 * MINUTE, false)],
    );
    insert(
        &conn,
        "input_edges",
        &[(5 * HOUR, true), (5 * HOUR + MINUTE, false)],
    );
    assert_eq!(
        activity(&conn, &w, 6 * HOUR, Vec::new()),
        json!([[MINUTE, MINUTE, 1], [2 * MINUTE, 2 * HOUR - 2 * MINUTE, 0]])
    );
}

#[test]
fn should_keep_activity_edges_before_the_first_input_edge_when_input_starts_mid_window() {
    let conn = temp_db("handover");
    let w = window(HOUR, 3 * HOUR);
    insert(
        &conn,
        "activity_edges",
        &[
            (HOUR + MINUTE, true),
            (HOUR + 2 * MINUTE, false),
            (HOUR + 40 * MINUTE, true),
        ],
    );
    insert(
        &conn,
        "input_edges",
        &[(HOUR + 30 * MINUTE, true), (HOUR + 35 * MINUTE, false)],
    );
    assert_eq!(
        activity(&conn, &w, 4 * HOUR, Vec::new()),
        json!([
            [MINUTE, MINUTE, 1],
            [2 * MINUTE, 28 * MINUTE, 0],
            [30 * MINUTE, 6 * MINUTE, 1],
            [36 * MINUTE, HOUR + 24 * MINUTE, 0]
        ])
    );
}

#[test]
fn should_ignore_live_activity_edges_when_input_edges_cover_the_window() {
    let conn = temp_db("live");
    let w = window(HOUR, 3 * HOUR);
    insert(
        &conn,
        "input_edges",
        &[(HOUR + 30 * MINUTE, true), (HOUR + 35 * MINUTE, false)],
    );
    let live = vec![(HOUR + 31 * MINUTE, false), (HOUR + 50 * MINUTE, true)];
    assert_eq!(
        activity(&conn, &w, 4 * HOUR, live),
        json!([
            [30 * MINUTE, 6 * MINUTE, 1],
            [36 * MINUTE, HOUR + 24 * MINUTE, 0]
        ])
    );
}

#[test]
fn should_leave_activity_unchanged_when_stored_has_no_input() {
    let w = window(0, HOUR);
    let data = envelope_stored(
        history(2 * HOUR, vec![(MINUTE, true), (2 * MINUTE, false)]),
        &w,
        &Stored::default(),
    );
    assert_eq!(
        data["activity"],
        json!([[MINUTE, MINUTE, 1], [2 * MINUTE, HOUR - 2 * MINUTE, 0]])
    );
}
