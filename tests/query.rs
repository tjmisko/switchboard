#![cfg(feature = "history")]
mod common;

use rusqlite::Connection;
use serde_json::{Value, json};
use std::path::PathBuf;
use switchboard::{
    history::query::{self, ListQuery},
    pricing::Catalog,
};

fn db(name: &str) -> (Connection, PathBuf) {
    let path = common::temp(name).join("history.sqlite");
    (switchboard::history::open(&path).unwrap(), path)
}

fn agent(conn: &Connection, pid: i64, starttime: i64, harness: &str, project: &str, session: Option<&str>) {
    conn.execute(
        "INSERT INTO harness_processes (pid, starttime, boot, harness, project, title, session, observed_at) VALUES (?1, ?2, x'0a0b', ?3, ?4, 't', ?5, 1000)",
        rusqlite::params![pid, starttime, harness, project, session],
    )
    .unwrap();
}

fn run(conn: &Connection, pid: i64, starttime: i64, session: &str, start: i64, end: i64, status: i64) {
    conn.execute(
        "INSERT INTO runs (pid, starttime, boot, session, start, end, status) VALUES (?1, ?2, x'0a0b', ?3, ?4, ?5, ?6)",
        rusqlite::params![pid, starttime, session, start, end, status],
    )
    .unwrap();
}

fn usage(conn: &Connection, session: &str, message: &str, model: &str, tokens: [i64; 4], cost: Option<i64>) {
    conn.execute(
        "INSERT INTO usage (session, message, event_at, at, pid, starttime, boot, model, input, output, cache_read, cache_create, cost_micros)
         VALUES (?1, ?2, 1, 1, 1, 1, x'00', ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![session, message, model, tokens[0], tokens[1], tokens[2], tokens[3], cost],
    )
    .unwrap();
}

fn catalog() -> Catalog {
    let body = json!({"data": [{"id": "anthropic/claude-opus-5.5", "pricing": {"prompt": "0.000004", "completion": "0", "input_cache_read": "0", "input_cache_write": "0"}}]});
    Catalog::parse(&body, 5).unwrap()
}

fn sessions(value: &Value) -> Vec<String> {
    value["sessions"].as_array().unwrap().iter().map(|s| s["session"].as_str().unwrap().to_string()).collect()
}

#[test]
fn should_find_a_session_by_its_id() {
    let (conn, _) = db("query-by-id");
    agent(&conn, 10, 20, "claude", "proj", Some("sess-a"));
    run(&conn, 10, 20, "sess-a", 100, 200, 1);
    let found = query::lookup(&conn, "sess-a");
    assert_eq!(found["v"], 1);
    assert_eq!(found["found"], true);
    assert_eq!(found["session"], "sess-a");
    assert_eq!(found["process"]["pid"], 10);
    assert_eq!(found["process"]["harness"], "claude");
    assert_eq!(found["process"]["boot"], "0a0b");
}

#[test]
fn should_find_a_session_by_pid_and_starttime_through_runs() {
    let (conn, _) = db("query-by-pid");
    agent(&conn, 10, 20, "claude", "proj", None);
    run(&conn, 10, 20, "sess-a", 100, 200, 1);
    let found = query::lookup(&conn, "10:20");
    assert_eq!(found["found"], true);
    assert_eq!(found["session"], "sess-a");
    assert_eq!(sessions(&found), ["sess-a"]);
    let bare = query::lookup(&conn, "10");
    assert_eq!(bare["session"], "sess-a");
}

#[test]
fn should_return_every_session_of_a_resumed_process() {
    let (conn, _) = db("query-resumed");
    agent(&conn, 10, 20, "claude", "proj", Some("sess-b"));
    run(&conn, 10, 20, "sess-a", 100, 200, 1);
    run(&conn, 10, 20, "sess-b", 300, 400, 2);
    let found = query::lookup(&conn, "10:20");
    assert_eq!(sessions(&found), ["sess-a", "sess-b"]);
    assert_eq!(found["session"], "sess-b");
    let by_session = query::lookup(&conn, "sess-a");
    assert_eq!(by_session["process"]["pid"], 10);
    assert_eq!(sessions(&by_session), ["sess-a", "sess-b"]);
}

#[test]
fn should_sum_tokens_and_estimated_cost_by_model() {
    let (conn, _) = db("query-cost");
    agent(&conn, 10, 20, "claude", "proj", Some("s"));
    run(&conn, 10, 20, "s", 0, 10, 1);
    usage(&conn, "s", "m1", "claude-opus-5-5", [1_000_000, 5, 0, 0], None);
    usage(&conn, "s", "m2", "claude-opus-5-5", [500_000, 7, 3, 2], None);
    let stats = query::session_stats(&conn, "s", Some(&catalog()));
    let models = stats["usage"]["models"].as_array().unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["input"], 1_500_000);
    assert_eq!(models[0]["output"], 12);
    assert_eq!(models[0]["cache_read"], 3);
    assert_eq!(models[0]["cache_create"], 2);
    assert_eq!(models[0]["messages"], 2);
    assert_eq!(models[0]["cost_micros"], 6_000_000);
    assert_eq!(stats["usage"]["cost_micros"], 6_000_000);
    assert_eq!(stats["usage"]["cost_complete"], true);
}

#[test]
fn should_report_unknown_cost_and_still_sum_tokens_when_the_catalog_lacks_the_model() {
    let (conn, _) = db("query-unknown-model");
    agent(&conn, 10, 20, "claude", "proj", Some("s"));
    usage(&conn, "s", "m1", "mystery-model", [10, 20, 30, 40], None);
    usage(&conn, "s", "m2", "mystery-model", [1, 2, 3, 4], None);
    let stats = query::session_stats(&conn, "s", Some(&catalog()));
    assert_eq!(stats["usage"]["models"][0]["input"], 11);
    assert_eq!(stats["usage"]["models"][0]["cache_create"], 44);
    assert_eq!(stats["usage"]["models"][0]["cost_micros"], Value::Null);
    assert_eq!(stats["usage"]["cost_micros"], Value::Null);
    assert_eq!(stats["usage"]["cost_complete"], false);
    let without = query::session_stats(&conn, "s", None);
    assert_eq!(without["usage"]["input"], 11);
    assert_eq!(without["usage"]["cost_micros"], Value::Null);
}

#[test]
fn should_prefer_a_reported_cost_when_a_usage_row_has_one() {
    let (conn, _) = db("query-reported");
    usage(&conn, "s", "m1", "mystery-model", [1, 1, 1, 1], Some(777));
    let stats = query::session_stats(&conn, "s", None);
    assert_eq!(stats["usage"]["cost_micros"], 777);
    assert_eq!(stats["usage"]["models"][0]["reported_messages"], 1);
}

#[test]
fn should_break_status_time_down_by_status() {
    let (conn, _) = db("query-status");
    agent(&conn, 10, 20, "claude", "proj", Some("s"));
    run(&conn, 10, 20, "s", 0, 100, 1);
    run(&conn, 10, 20, "s", 100, 130, 2);
    run(&conn, 10, 20, "s", 130, 200, 1);
    let stats = query::session_stats(&conn, "s", None);
    let by = stats["runs"]["by_status"].as_array().unwrap();
    let ms = |name: &str| by.iter().find(|s| s["status"] == name).unwrap()["ms"].as_i64().unwrap();
    assert_eq!(ms("working"), 170);
    assert_eq!(ms("idle"), 30);
    assert_eq!(stats["runs"]["first_seen"], 0);
    assert_eq!(stats["runs"]["last_seen"], 200);
}

#[test]
fn should_count_tool_calls_waits_and_children_when_a_session_has_them() {
    let (conn, _) = db("query-tools");
    run(&conn, 10, 20, "s", 0, 100, 1);
    conn.execute_batch(
        "INSERT INTO tool_calls VALUES ('s','w1','a',0,50,'ls','d','shell');
         INSERT INTO tool_calls VALUES ('s','w1','b',50,60,'cat','d','read');
         INSERT INTO tool_waits VALUES ('s','w1',0,30);
         INSERT INTO subagents VALUES ('s','c1','label',5,15,0,0);",
    )
    .unwrap();
    let stats = query::session_stats(&conn, "s", None);
    assert_eq!(stats["tools"]["calls"]["count"], 2);
    assert_eq!(stats["tools"]["calls"]["ms"], 60);
    assert_eq!(stats["tools"]["calls"]["by_category"][0]["category"], "read");
    assert_eq!(stats["tools"]["waits"]["count"], 1);
    assert_eq!(stats["tools"]["waits"]["by_writer"][0]["ms"], 30);
    assert_eq!(stats["children"]["count"], 1);
    assert_eq!(stats["children"]["items"][0]["id"], "c1");
}

fn seeded_list(name: &str, count: i64) -> Connection {
    let (conn, _) = db(name);
    agent(&conn, 1, 1, "claude", "proj", None);
    for n in 0..count {
        // Pairs of sessions share a last_seen so the tie-break on session matters.
        run(&conn, 1, 1, &format!("s{n:02}"), n * 10, 1000 + (n / 2) * 10, 1);
    }
    conn
}

fn drain(conn: &Connection, limit: usize) -> Vec<String> {
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = query::list(conn, &ListQuery { limit: Some(limit), after: after.clone(), ..Default::default() });
        assert!(!query::is_error(&page), "{page}");
        seen.extend(sessions(&page));
        match page["next"].as_str() {
            Some(next) => after = Some(next.to_string()),
            None => return seen,
        }
    }
}

#[test]
fn should_page_a_list_by_last_seen_without_repeats_or_gaps() {
    let conn = seeded_list("query-page", 11);
    let all = drain(&conn, 100);
    assert_eq!(all.len(), 11);
    assert_eq!(all[0], "s10");
    let paged = drain(&conn, 3);
    assert_eq!(paged, all);
}

#[test]
fn should_continue_a_list_when_the_cursor_names_a_deleted_row() {
    let conn = seeded_list("query-cursor-deleted", 10);
    let first = query::list(&conn, &ListQuery { limit: Some(3), ..Default::default() });
    let cursor = first["next"].as_str().unwrap().to_string();
    let last = sessions(&first).pop().unwrap();
    conn.execute("DELETE FROM runs WHERE session = ?1", [&last]).unwrap();
    let next = query::list(&conn, &ListQuery { after: Some(cursor), limit: Some(100), ..Default::default() });
    assert!(!query::is_error(&next), "{next}");
    assert_eq!(sessions(&next).len(), 7);
    assert!(!sessions(&next).contains(&last));
}

#[test]
fn should_reject_a_malformed_cursor() {
    let (conn, _) = db("query-bad-cursor");
    for bad in ["", "nope", "x:y", ":s"] {
        let value = query::list(&conn, &ListQuery { after: Some(bad.into()), ..Default::default() });
        assert!(query::is_error(&value), "{bad}: {value}");
    }
}

#[test]
fn should_refuse_a_limit_of_zero_and_clamp_a_huge_limit() {
    let conn = seeded_list("query-limit", 5);
    let zero = query::list(&conn, &ListQuery { limit: Some(0), ..Default::default() });
    assert!(query::is_error(&zero));
    let huge = query::list(&conn, &ListQuery { limit: Some(usize::MAX), ..Default::default() });
    assert_eq!(huge["limit"], query::MAX_LIMIT);
    assert_eq!(huge["sessions"].as_array().unwrap().len(), 5);
    assert_eq!(huge["next"], Value::Null);
}

#[test]
fn should_filter_a_list_by_project_harness_status_and_time() {
    let (conn, _) = db("query-filters");
    agent(&conn, 1, 1, "claude", "alpha", None);
    agent(&conn, 2, 2, "codex", "beta", None);
    run(&conn, 1, 1, "a", 0, 100, 1);
    run(&conn, 2, 2, "b", 200, 300, 2);
    let ids = |q: ListQuery| sessions(&query::list(&conn, &q));
    assert_eq!(ids(ListQuery { project: Some("beta".into()), ..Default::default() }), ["b"]);
    assert_eq!(ids(ListQuery { harness: Some("claude".into()), ..Default::default() }), ["a"]);
    assert_eq!(ids(ListQuery { status: Some("idle".into()), ..Default::default() }), ["b"]);
    assert_eq!(ids(ListQuery { since: Some(150), ..Default::default() }), ["b"]);
    assert_eq!(ids(ListQuery { until: Some(150), ..Default::default() }), ["a"]);
    let bad = query::list(&conn, &ListQuery { status: Some("bogus".into()), ..Default::default() });
    assert!(query::is_error(&bad));
}

#[test]
fn should_return_not_found_without_an_error_when_the_session_is_unknown() {
    let (conn, _) = db("query-unknown");
    let found = query::lookup(&conn, "no-such-session");
    assert_eq!(found["found"], false);
    assert!(!query::is_error(&found));
    let stats = query::session_stats(&conn, "no-such-session", None);
    assert_eq!(stats["found"], false);
    assert!(!query::is_error(&stats));
    let process = query::lookup(&conn, "999999:1");
    assert_eq!(process["found"], false);
}

#[test]
fn should_return_an_error_when_the_process_argument_is_malformed() {
    let (conn, _) = db("query-malformed");
    for bad in ["12:", "12:abc", "12:3:4", "99999999999999999999:1", "12:-1", ""] {
        let value = query::lookup(&conn, bad);
        assert!(query::is_error(&value), "{bad}: {value}");
        assert_eq!(value["v"], 1);
    }
}

#[test]
fn should_treat_a_non_numeric_argument_as_a_session_id() {
    let (conn, _) = db("query-sql-text");
    let found = query::lookup(&conn, "x'; DROP TABLE runs; --");
    assert_eq!(found["found"], false);
}

#[test]
fn should_refuse_a_schema_newer_than_it_understands() {
    let (conn, path) = db("query-newer");
    conn.pragma_update(None, "user_version", 12).unwrap();
    drop(conn);
    let error = query::open_read_only(&path).unwrap_err();
    assert!(error.contains("v12") && error.contains("newer"), "{error}");
}

#[test]
fn should_read_a_v11_schema_and_refuse_older_ones() {
    let (conn, path) = db("query-v11");
    agent(&conn, 10, 20, "claude", "proj", Some("s"));
    conn.pragma_update(None, "user_version", 11).unwrap();
    drop(conn);
    let conn = query::open_read_only(&path).unwrap();
    assert_eq!(query::lookup(&conn, "s")["found"], true);
    drop(conn);
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 10).unwrap();
    drop(conn);
    let error = query::open_read_only(&path).unwrap_err();
    assert!(error.contains("v10") && error.contains("older"), "{error}");
}

#[test]
fn should_report_a_missing_database_without_creating_it() {
    let path = common::temp("query-missing").join("history.sqlite");
    let error = query::open_read_only(&path).unwrap_err();
    assert!(error.contains("not found"), "{error}");
    assert!(!path.exists());
}

#[test]
fn should_fail_a_write_when_the_database_is_opened_read_only() {
    let (conn, path) = db("query-readonly");
    run(&conn, 1, 1, "s", 0, 1, 1);
    drop(conn);
    let conn = query::open_read_only(&path).unwrap();
    assert!(conn.execute("DELETE FROM runs", []).is_err());
    assert!(conn.execute("CREATE TABLE x (a)", []).is_err());
    assert_eq!(query::lookup(&conn, "s")["found"], true);
}

#[test]
fn should_identify_the_caller_from_the_session_environment_when_the_database_knows_it() {
    let (conn, _) = db("query-whoami");
    agent(&conn, 10, 20, "claude", "proj", Some("sess-a"));
    run(&conn, 10, 20, "sess-a", 0, 10, 1);
    usage(&conn, "sess-a", "m1", "claude-opus-5-5", [1, 1, 1, 1], None);
    let env = |name: &str| (name == "CODEX_THREAD_ID").then(|| "sess-a".to_string());
    let who = query::whoami_from_env(&conn, env).unwrap();
    assert_eq!(who["harness"], "claude");
    assert_eq!(who["model"], "claude-opus-5-5");
    assert_eq!(who["session"], "sess-a");
    assert!(query::whoami_from_env(&conn, |_| None).is_none());
    assert!(query::whoami_from_env(&conn, |_| Some("unknown".into())).is_none());
    assert!(query::whoami_from_env(&conn, |_| Some(String::new())).is_none());
}

#[test]
fn should_pick_the_latest_runs_process_status_harness_and_project_when_a_session_has_several_runs() {
    let (conn, _) = db("query-list-latest");
    agent(&conn, 1, 1, "claude", "old-project", None);
    agent(&conn, 2, 2, "codex", "new-project", None);
    run(&conn, 1, 1, "s", 0, 100, 1);
    run(&conn, 2, 2, "s", 100, 150, 2);
    run(&conn, 2, 2, "s", 150, 300, 3);
    run(&conn, 1, 1, "s", 50, 200, 1);
    run(&conn, 1, 1, "other", 10, 20, 1);
    let list = query::list(&conn, &ListQuery::default());
    let rows = list["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let s = &rows[0];
    assert_eq!(s["session"], "s");
    assert_eq!(s["first_seen"], 0);
    assert_eq!(s["last_seen"], 300);
    assert_eq!(s["status"], "permission");
    assert_eq!(s["harness"], "codex");
    assert_eq!(s["project"], "new-project");
    assert_eq!(s["process"], "2:2:0A0B");
    assert_eq!(rows[1]["session"], "other");
    assert_eq!(rows[1]["project"], "old-project");
}

#[test]
fn should_keep_a_session_with_null_harness_and_project_when_its_latest_run_has_no_agents_row() {
    let (conn, _) = db("query-list-no-agent");
    agent(&conn, 1, 1, "claude", "proj", None);
    run(&conn, 1, 1, "s", 0, 100, 1);
    run(&conn, 9, 9, "s", 100, 200, 2);
    let list = query::list(&conn, &ListQuery::default());
    let rows = list["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["harness"], Value::Null);
    assert_eq!(rows[0]["project"], Value::Null);
    assert_eq!(rows[0]["status"], "idle");
    assert_eq!(rows[0]["process"], "9:9:0A0B");
}
