#![cfg(feature = "dashboard")]
mod common;

use rusqlite::Connection;
use serde_json::Value;
use std::path::PathBuf;
use switchboard::{
    history::query::{self, ListQuery},
    web::query_response,
};

fn db(name: &str) -> (Connection, PathBuf) {
    let path = common::temp(name).join("history.sqlite");
    (switchboard::history::open(&path).unwrap(), path)
}

fn seed(conn: &Connection) {
    for (pid, session, project, end) in [
        (10, "sess-a", "alpha", 200),
        (11, "sess-b", "beta", 300),
        (12, "sess-c", "alpha", 400),
    ] {
        conn.execute(
            "INSERT INTO harness_processes (pid, starttime, boot, harness, project, title, session, observed_at) VALUES (?1, 1, x'0a0b', 'claude', ?2, 't', ?3, 1000)",
            rusqlite::params![pid, project, session],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runs (pid, starttime, boot, session, start, end, status) VALUES (?1, 1, x'0a0b', ?2, 100, ?3, 1)",
            rusqlite::params![pid, session, end],
        )
        .unwrap();
    }
}

fn seeded(name: &str) -> (Connection, PathBuf) {
    let (conn, path) = db(name);
    seed(&conn);
    (conn, path)
}

#[test]
fn should_return_the_module_json_when_the_session_exists() {
    let (conn, path) = seeded("http-session");
    let (status, body) = query_response(&path, "/api/query/session/sess-a").unwrap();
    assert_eq!(status, 200);
    assert_eq!(body, query::session_stats_cached(&conn, "sess-a"));
    assert_eq!(body["found"], true);
}

#[test]
fn should_answer_200_with_found_false_when_the_session_is_unknown() {
    let (_conn, path) = seeded("http-unknown");
    let (status, body) = query_response(&path, "/api/query/session/nope").unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["found"], false);
    assert_eq!(body["v"], 2);
}

#[test]
fn should_return_the_module_json_when_listing_with_filters() {
    let (conn, path) = seeded("http-list");
    let (status, body) = query_response(
        &path,
        "/api/query/list?project=alpha&harness=claude&limit=1&since=0&until=1000&status=working",
    )
    .unwrap();
    let expected = query::list(
        &conn,
        &ListQuery {
            project: Some("alpha".into()),
            harness: Some("claude".into()),
            status: Some("working".into()),
            since: Some(0),
            until: Some(1000),
            limit: Some(1),
            ..Default::default()
        },
    );
    assert!(!query::is_error(&expected));
    assert_eq!(body["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(status, 200);
    assert_eq!(body, expected);
}

#[test]
fn should_page_the_list_by_cursor_without_repeats_when_following_next() {
    let (_conn, path) = seeded("http-page");
    let (_, first) = query_response(&path, "/api/query/list?limit=2").unwrap();
    let next = first["next"].as_str().unwrap().to_string();
    let (status, second) = query_response(
        &path,
        &format!("/api/query/list?limit=2&after={}", next.replace(':', "%3A")),
    )
    .unwrap();
    assert_eq!(status, 200);
    let names = |v: &Value| {
        v["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["session"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&first), ["sess-c", "sess-b"]);
    assert_eq!(names(&second), ["sess-a"]);
}

#[test]
fn should_answer_400_with_the_error_envelope_when_the_limit_is_bad() {
    let (_conn, path) = seeded("http-limit");
    for limit in ["abc", "0", "-1", "", "1.5", "99999999999999999999"] {
        let (status, body) =
            query_response(&path, &format!("/api/query/list?limit={limit}")).unwrap();
        assert_eq!(status, 400, "{limit:?}");
        assert_eq!(body["v"], 2, "{limit:?}");
        assert!(body["error"].is_string(), "{limit:?}");
    }
}

#[test]
fn should_answer_400_when_since_until_status_cursor_or_parameter_is_bad() {
    let (_conn, path) = seeded("http-bad");
    for q in [
        "since=yesterday",
        "until=",
        "status=bogus",
        "after=garbage",
        "colour=red",
        "limit=%FF",
        "project=%zz",
    ] {
        let (status, body) = query_response(&path, &format!("/api/query/list?{q}")).unwrap();
        assert_eq!(status, 400, "{q}");
        assert!(body["error"].is_string(), "{q}");
    }
}

#[test]
fn should_list_everything_when_the_query_string_is_absent() {
    let (conn, path) = seeded("http-bare");
    let (status, body) = query_response(&path, "/api/query/list").unwrap();
    assert_eq!(status, 200);
    assert_eq!(body, query::list(&conn, &ListQuery::default()));
}

#[test]
fn should_treat_encoded_slashes_and_dot_dot_as_plain_ids_when_looking_up_a_session() {
    let (_conn, path) = seeded("http-encoded");
    for id in [
        "a%2Fb",
        "%2e%2e",
        "..",
        "%2e%2e%2f%2e%2e%2fetc%2fpasswd",
        "sess-a%27%20OR%201%3D1",
    ] {
        let (status, body) = query_response(&path, &format!("/api/query/session/{id}")).unwrap();
        assert_eq!(status, 200, "{id}");
        assert_eq!(body["found"], false, "{id}");
    }
}

#[test]
fn should_not_route_when_the_session_path_has_a_raw_slash_or_no_id() {
    let (_conn, path) = seeded("http-raw-slash");
    for p in [
        "/api/query/session/a/b",
        "/api/query/session/../list",
        "/api/query/session/",
        "/api/query/session",
    ] {
        let (status, body) = query_response(&path, p).unwrap();
        assert!(status == 400 || status == 404, "{p}: {status}");
        assert!(body["error"].is_string(), "{p}");
    }
}

#[test]
fn should_answer_400_when_the_session_id_is_not_utf8_or_holds_a_nul() {
    let (_conn, path) = seeded("http-utf8");
    for id in ["%FF%FE", "a%00b", "%zz"] {
        let (status, _) = query_response(&path, &format!("/api/query/session/{id}")).unwrap();
        assert_eq!(status, 400, "{id}");
    }
}

#[test]
fn should_decode_percent_escapes_when_the_session_id_has_them() {
    let (conn, path) = db("http-decode");
    conn.execute("INSERT INTO runs (pid, starttime, boot, session, start, end, status) VALUES (1, 1, x'00', 'a b', 1, 2, 1)", []).unwrap();
    let (_, body) = query_response(&path, "/api/query/session/a%20b").unwrap();
    assert_eq!(body["found"], true);
    assert_eq!(body["session"], "a b");
}

#[test]
fn should_answer_503_with_the_error_envelope_when_the_database_is_missing() {
    let path = common::temp("http-missing").join("absent.sqlite");
    for p in ["/api/query/session/x", "/api/query/list"] {
        let (status, body) = query_response(&path, p).unwrap();
        assert_eq!(status, 503, "{p}");
        assert_eq!(body["v"], 2);
        assert!(body["error"].is_string());
    }
}

#[test]
fn should_answer_503_when_the_schema_is_newer_than_the_binary() {
    let (conn, path) = seeded("http-newer");
    conn.pragma_update(None, "user_version", 9999).unwrap();
    let (status, body) = query_response(&path, "/api/query/list").unwrap();
    assert_eq!(status, 503);
    assert!(body["error"].as_str().unwrap().contains("newer"));
}

#[test]
fn should_answer_404_when_the_query_route_is_unknown() {
    let (_conn, path) = seeded("http-route");
    let (status, body) = query_response(&path, "/api/query/nothing").unwrap();
    assert_eq!(status, 404);
    assert!(body["error"].is_string());
}

#[test]
fn should_not_claim_paths_outside_the_query_api() {
    let (_conn, path) = seeded("http-outside");
    for p in ["/api/live", "/api/queryx", "/", "/api/query"] {
        assert!(query_response(&path, p).is_none(), "{p}");
    }
}

#[test]
fn should_not_write_to_the_database_when_serving_queries() {
    let (_conn, path) = seeded("http-readonly");
    let before = std::fs::metadata(&path).unwrap().len();
    query_response(&path, "/api/query/list").unwrap();
    query_response(&path, "/api/query/session/sess-a").unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), before);
}

#[test]
fn should_serve_v2_by_default_and_v1_when_asked() {
    let (conn, path) = seeded("http-versions");
    let (_, v2) = query_response(&path, "/api/query/session/sess-a").unwrap();
    assert_eq!(v2["v"], 2);
    assert!(v2.get("provider").is_some());
    let (status, v1) = query_response(&path, "/api/query/session/sess-a?v=1").unwrap();
    assert_eq!(status, 200);
    assert_eq!(v1, query::session_stats_cached_as(&conn, "sess-a", 1));
    assert!(v1.get("provider").is_none());
    let (_, list) = query_response(&path, "/api/query/list?v=1").unwrap();
    assert_eq!(list["v"], 1);
    assert!(list["sessions"][0].get("provider").is_none());
    let (_, list2) = query_response(&path, "/api/query/list?v=2").unwrap();
    assert_eq!(list2["v"], 2);
}

#[test]
fn should_answer_400_when_the_version_is_unknown() {
    let (_conn, path) = seeded("http-bad-version");
    for p in [
        "/api/query/list?v=3",
        "/api/query/list?v=",
        "/api/query/session/sess-a?v=x",
    ] {
        let (status, body) = query_response(&path, p).unwrap();
        assert_eq!(status, 400, "{p}");
        assert!(body["error"].is_string(), "{p}");
    }
}

#[test]
fn should_filter_the_list_by_provider_when_the_parameter_is_given() {
    let (conn, path) = seeded("http-provider");
    conn.execute("INSERT INTO harness_sessions (session, harness, provider, model, project, title, first_seen, last_seen) VALUES ('sess-b', 'claude', 'openai', 'm', 'beta', 't', 1, 2)", []).unwrap();
    let (status, body) = query_response(&path, "/api/query/list?provider=openai").unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(body["sessions"][0]["session"], "sess-b");
    assert_eq!(body["sessions"][0]["provider"], "openai");
    let (_, v1) = query_response(&path, "/api/query/list?v=1&provider=openai").unwrap();
    assert_eq!(v1["v"], 1);
}

mod whoami {
    use serde_json::{Value, json};
    use switchboard::web::whoami_response;

    fn found(_: Option<i32>) -> Result<Value, i32> {
        Ok(json!({"v": 1, "harness": "claude", "session": "s"}))
    }

    #[test]
    fn should_answer_200_with_the_object_when_the_pid_is_found() {
        let seen = std::cell::Cell::new(None);
        let (status, body) = whoami_response("pid=42", &|pid| {
            seen.set(pid);
            found(pid)
        });
        assert_eq!(status, 200);
        assert_eq!(body, json!({"v": 1, "harness": "claude", "session": "s"}));
        assert_eq!(seen.get(), Some(42));
    }

    #[test]
    fn should_answer_404_when_the_pid_is_not_in_a_known_session() {
        let (status, body) = whoami_response("pid=42", &|_| Err(3));
        assert_eq!(status, 404);
        assert_eq!(body["v"], 1);
        assert!(body["error"].is_string());
    }

    #[test]
    fn should_answer_503_when_switchboard_is_unavailable() {
        let (status, body) = whoami_response("pid=42", &|_| Err(4));
        assert_eq!(status, 503);
        assert!(body["error"].is_string());
    }

    #[test]
    fn should_answer_400_without_calling_the_lookup_when_the_pid_is_missing_or_bad() {
        for qs in [
            "",
            "pid=",
            "pid=abc",
            "pid=0",
            "pid=-5",
            "pid=99999999999",
            "pid=1.5",
            "other=1",
            "pid=1&x=2",
        ] {
            let (status, body) = whoami_response(qs, &|_| panic!("looked up for {qs:?}"));
            assert_eq!(status, 400, "{qs:?}");
            assert_eq!(body["v"], 1, "{qs:?}");
            assert!(body["error"].is_string(), "{qs:?}");
        }
    }

    #[test]
    fn should_answer_400_when_whoami_is_routed_without_a_pid() {
        let path = std::path::Path::new("/nonexistent/history.sqlite");
        let (status, _) = switchboard::web::query_response(path, "/api/query/whoami").unwrap();
        assert_eq!(status, 400);
    }
}
