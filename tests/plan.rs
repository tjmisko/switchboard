#![cfg(feature = "dashboard")]
mod common;

use serde_json::json;
use switchboard::plan::{
    Sample, Spend, attribute, claude_samples, codex_samples, feed_samples, last_rate_limits,
    latest, newest_rollouts, poll, read_feed,
};

const RESET: &str = "2026-11-25T04:00:00.296013+00:00";
const RESET_MS: i64 = 1_795_579_200_296;

fn sample(limit: &str, model: Option<&str>, at: i64, percent: f64, resets_at: i64) -> Sample {
    Sample {
        provider: "claude".into(),
        limit: limit.into(),
        label: limit.into(),
        model: model.map(String::from),
        at,
        percent,
        resets_at: Some(resets_at),
    }
}

fn spend<'a>(session: &'a str, model: &'a str, at: i64, weight: u64) -> Spend<'a> {
    Spend {
        at,
        provider: "claude",
        model,
        session,
        weight,
    }
}

#[test]
fn should_read_every_limit_when_the_usage_endpoint_lists_limits() {
    let body = json!({"seven_day": {"utilization": 57.0}, "limits": [
        {"kind": "weekly_all", "group": "weekly", "percent": 57, "resets_at": RESET, "scope": null},
        {"kind": "weekly_scoped", "group": "weekly", "percent": 86, "resets_at": RESET,
            "scope": {"model": {"id": null, "display_name": "Fable"}, "surface": null}}]});
    let samples = claude_samples(&body, 5);
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].id(), "claude:weekly_all");
    assert_eq!(samples[0].label, "Weekly");
    assert_eq!(samples[0].percent, 57.0);
    assert_eq!(samples[0].resets_at, Some(RESET_MS));
    assert_eq!(samples[0].at, 5);
    assert_eq!(samples[1].id(), "claude:weekly_scoped:fable");
    assert_eq!(samples[1].label, "Weekly · Fable");
    assert_eq!(samples[1].model.as_deref(), Some("fable"));
}

#[test]
fn should_return_no_samples_when_the_body_has_no_limits_list() {
    let windows = json!({"five_hour": {"utilization": 3.0, "resets_at": RESET},
        "seven_day": {"utilization": 52.0, "resets_at": RESET}});
    let mut empty = windows.clone();
    empty["limits"] = json!([]);
    for body in [windows, empty] {
        assert!(claude_samples(&body, 5).is_empty(), "{body}");
    }
}

#[test]
fn should_skip_a_limit_without_a_kind_or_a_usable_percent() {
    let body = json!({"limits": [
        {"kind": "", "percent": 5}, {"percent": 5}, {"kind": "weekly_all", "percent": "57"},
        {"kind": "weekly_all", "percent": -1}, {"kind": "weekly_all"}, "junk",
        {"kind": "weekly_all", "percent": 3, "resets_at": "not a time"}]});
    let samples = claude_samples(&body, 5);
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].resets_at, None);
}

#[test]
fn should_return_nothing_when_the_body_is_not_a_usage_report() {
    for body in [
        json!(null),
        json!("x"),
        json!({"error": {"type": "authentication_error"}}),
    ] {
        assert!(claude_samples(&body, 5).is_empty(), "{body}");
    }
}

#[test]
fn should_read_both_codex_windows_from_a_rollout_token_count_line() {
    let line = json!({"timestamp": "2026-11-05T19:20:00.000Z", "type": "event_msg", "payload": {"type": "token_count",
        "rate_limits": {"primary": {"used_percent": 49.0, "window_minutes": 300, "resets_at": 1793917142},
            "secondary": {"used_percent": 36.0, "window_minutes": 10080, "resets_at": 1793989860},
            "plan_type": "plus"}}});
    let samples = codex_samples(&line);
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].id(), "codex:window_300m");
    assert_eq!(samples[0].label, "5-hour");
    assert_eq!(samples[0].resets_at, Some(1_793_917_142_000));
    assert_eq!(samples[1].label, "Weekly");
    assert_eq!(samples[1].percent, 36.0);
    assert_eq!(samples[0].at, 1_793_906_400_000);
}

#[test]
fn should_skip_a_codex_line_without_a_timestamp_or_window() {
    assert!(codex_samples(&json!({"payload": {"rate_limits": {"primary": {"used_percent": 1.0, "window_minutes": 300}}}})).is_empty());
    let line = json!({"timestamp": "2026-11-05T19:20:00Z", "payload": {"rate_limits": {"primary": {"used_percent": 1.0}, "secondary": null}}});
    assert!(codex_samples(&line).is_empty());
}

#[test]
fn should_split_a_rise_across_sessions_by_weight() {
    let samples = [
        sample("weekly_all", None, 100, 50.0, 9),
        sample("weekly_all", None, 200, 54.0, 9),
    ];
    let spends = [
        spend("a", "claude-opus-5-5", 150, 3),
        spend("b", "claude-fable-5-2", 200, 1),
    ];
    let shares = attribute(&samples, &spends, 0);
    assert_eq!(shares.sessions["a"]["claude:weekly_all"], 3.0);
    assert_eq!(shares.sessions["b"]["claude:weekly_all"], 1.0);
    assert!(shares.unattributed.is_empty());
}

#[test]
fn should_split_a_model_scoped_limit_only_across_that_model() {
    let samples = [
        sample("weekly_scoped:fable", Some("fable"), 100, 80.0, 9),
        sample("weekly_scoped:fable", Some("fable"), 200, 86.0, 9),
    ];
    let spends = [
        spend("a", "claude-opus-5-5", 150, 100),
        spend("b", "claude-fable-5-2", 150, 1),
    ];
    let shares = attribute(&samples, &spends, 0);
    assert_eq!(shares.sessions["b"]["claude:weekly_scoped:fable"], 6.0);
    assert!(!shares.sessions.contains_key("a"));
}

#[test]
fn should_count_from_zero_when_a_limit_resets_between_readings() {
    let samples = [
        sample("five_hour", None, 100, 90.0, 9),
        sample("five_hour", None, 200, 7.0, 9 + 5 * 3_600_000),
    ];
    let shares = attribute(&samples, &[spend("a", "m", 150, 1)], 0);
    assert_eq!(shares.sessions["a"]["claude:five_hour"], 7.0);
}

#[test]
fn should_ignore_a_flat_or_falling_reading() {
    let samples = [
        sample("w", None, 100, 50.0, 9),
        sample("w", None, 200, 50.0, 9),
        sample("w", None, 300, 49.0, 9),
    ];
    let shares = attribute(
        &samples,
        &[spend("a", "m", 150, 1), spend("a", "m", 250, 1)],
        0,
    );
    assert!(shares.sessions.is_empty());
    assert!(shares.unattributed.is_empty());
}

#[test]
fn should_keep_a_rise_unattributed_when_no_session_spent_in_that_interval() {
    let samples = [
        sample("w", None, 100, 50.0, 9),
        sample("w", None, 200, 52.5, 9),
    ];
    let spends = [
        spend("a", "m", 100, 1),
        spend("a", "m", 201, 1),
        Spend {
            provider: "codex",
            ..spend("a", "m", 150, 1)
        },
    ];
    let shares = attribute(&samples, &spends, 0);
    assert!(shares.sessions.is_empty());
    assert_eq!(shares.unattributed["claude:w"], 2.5);
}

#[test]
fn should_skip_rises_that_ended_before_the_window() {
    let samples = [
        sample("w", None, 100, 50.0, 9),
        sample("w", None, 200, 52.0, 9),
        sample("w", None, 300, 53.0, 9),
    ];
    let shares = attribute(
        &samples,
        &[spend("a", "m", 150, 1), spend("a", "m", 250, 1)],
        200,
    );
    assert_eq!(shares.sessions["a"]["claude:w"], 1.0);
}

#[test]
fn should_pick_the_newest_reading_of_each_limit_before_the_cutoff() {
    let samples = [
        sample("a", None, 100, 1.0, 9),
        sample("a", None, 300, 3.0, 9),
        sample("a", None, 200, 2.0, 9),
        sample("b", None, 50, 9.0, 9),
    ];
    let newest = latest(&samples, 300);
    assert_eq!(
        newest
            .iter()
            .map(|s| (s.limit.as_str(), s.percent))
            .collect::<Vec<_>>(),
        [("a", 2.0), ("b", 9.0)]
    );
}

#[test]
fn should_list_the_newest_rollouts_first_across_days() {
    let sessions = common::scratch(format!("switchboard-plan-rollouts-{}", std::process::id()));
    for (day, file) in [
        ("2026/10/31", "rollout-a.jsonl"),
        ("2026/11/01", "rollout-b.jsonl"),
        ("2026/11/01", "rollout-c.jsonl"),
        ("2026/11/01", "notes.txt"),
    ] {
        let dir = sessions.join(day);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), "").unwrap();
    }
    let names: Vec<_> = newest_rollouts(&sessions, 8)
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        ["rollout-c.jsonl", "rollout-b.jsonl", "rollout-a.jsonl"]
    );
    assert_eq!(newest_rollouts(&sessions, 2).len(), 2);
    assert!(newest_rollouts(&sessions.join("absent"), 8).is_empty());
}

#[test]
fn should_take_the_last_rate_limits_line_in_a_rollout() {
    let path = common::scratch(format!(
        "switchboard-plan-rollout-{}.jsonl",
        std::process::id()
    ));
    let line = |percent: f64| {
        json!({"timestamp": "2026-11-05T19:20:00Z", "payload": {"type": "token_count",
        "rate_limits": {"primary": {"used_percent": percent, "window_minutes": 300, "resets_at": 1}}}}).to_string()
    };
    std::fs::write(
        &path,
        format!(
            "{}\n{}\n{{\"type\":\"other\"}}\nnot json \"rate_limits\"\n",
            line(10.0),
            line(20.0)
        ),
    )
    .unwrap();
    let samples = last_rate_limits(&path).unwrap();
    assert_eq!(samples[0].percent, 20.0);
    std::fs::write(&path, "{\"type\":\"session_meta\"}\n").unwrap();
    assert!(last_rate_limits(&path).is_none());
}

#[test]
fn should_store_each_reading_once_and_read_a_window_back() {
    let path = common::scratch(format!("switchboard-plan-store-{}", std::process::id()))
        .join("history.sqlite");
    let mut conn = switchboard::history::open(&path).unwrap();
    let first = sample("weekly_scoped:fable", Some("fable"), 100, 80.0, 9);
    switchboard::history::write_plan(&mut conn, &[first.clone(), sample("w", None, 300, 1.0, 9)])
        .unwrap();
    switchboard::history::write_plan(&mut conn, std::slice::from_ref(&first)).unwrap();
    let back = switchboard::history::read_plan_file(&path, 0, 300);
    assert_eq!(back, vec![first]);
    assert!(
        switchboard::history::read_plan_file(&path.with_file_name("absent.sqlite"), 0, 300)
            .is_empty()
    );
}

#[test]
fn should_treat_a_reset_time_that_wobbles_by_under_an_hour_as_the_same_window() {
    let samples = [
        sample("w", None, 100, 57.0, RESET_MS),
        sample("w", None, 200, 58.0, RESET_MS - 537),
    ];
    let shares = attribute(&samples, &[spend("a", "m", 150, 1)], 0);
    assert_eq!(shares.sessions["a"]["claude:w"], 1.0);
}

#[cfg(feature = "dashboard")]
#[test]
fn should_read_a_429_and_its_retry_after_from_the_status_line() {
    use std::time::Duration;
    use switchboard::plan::limited;
    let stderr = "curl: (22) The requested URL returned error: 429\nstatus 429 1800\n";
    assert_eq!(limited(stderr), Some(Some(Duration::from_secs(1800))));
    assert_eq!(limited("status 429 \n"), Some(None));
    assert_eq!(limited("status 403 \n"), None);
    assert_eq!(limited("curl: (6) Could not resolve host"), None);
}

#[cfg(feature = "dashboard")]
#[test]
fn should_double_the_wait_after_a_429_within_five_minutes_and_six_hours() {
    use std::time::Duration;
    use switchboard::plan::backoff;
    let min = Duration::from_secs(5 * 60);
    assert_eq!(backoff(min, None), min * 2);
    assert_eq!(
        backoff(Duration::from_secs(5 * 60 * 60), None),
        Duration::from_secs(6 * 60 * 60)
    );
    assert_eq!(backoff(min, Some(Duration::from_secs(10))), min);
    assert_eq!(
        backoff(min, Some(Duration::from_secs(1800))),
        Duration::from_secs(1800)
    );
}

#[test]
fn should_take_named_claude_windows_and_codex_windows_from_a_feed() {
    let feed = json!({"connections": {
        "personal": {"kind": "claude", "fetched_at": 7, "windows": {
            "five_hour": {"label": "5-hour", "percent": 12.0},
            "seven_day_opus": {"label": "Weekly · Opus", "model": "opus", "percent": 60.0}}},
        "tools": {"kind": "codex", "fetched_at": 9, "windows": {
            "window_43200m": {"label": "30-day", "percent": 0.0, "resets_at": 1_797_882_900_000_i64}}}}});
    let samples = feed_samples(&feed);
    let ids: Vec<_> = samples.iter().map(Sample::id).collect();
    assert_eq!(
        ids,
        [
            "claude:five_hour",
            "claude:seven_day_opus",
            "codex:window_43200m"
        ]
    );
    assert_eq!(samples[2].at, 9);
    assert_eq!(samples[2].label, "30-day");
}

#[test]
fn should_skip_feed_windows_without_a_reading_time_label_or_usable_percent() {
    let feed = json!({"connections": {
        "personal": {"kind": "claude", "windows": {"five_hour": {"label": "5-hour", "percent": 12.0}}},
        "unkind": {"fetched_at": 9, "windows": {"five_hour": {"label": "5-hour", "percent": 12.0}}},
        "tools": {"kind": "codex", "fetched_at": 9, "windows": {
            "window_300m": {"label": "", "percent": 5.0},
            "window_10080m": {"label": "Weekly", "percent": -1.0},
            "window_60m": {"label": "1-hour", "percent": "5"},
            "": {"label": "x", "percent": 1.0}}}}});
    assert!(feed_samples(&feed).is_empty());
    assert!(feed_samples(&json!(null)).is_empty());
    assert!(feed_samples(&json!({"connections": {"personal": {"kind": "claude", "fetched_at": 1, "windows": []}}})).is_empty());
}

fn feed_v2() -> serde_json::Value {
    json!({"version": 2, "written_at": 12, "connections": {
        "billing": {"kind": "anthropic-admin", "fetched_at": 8, "today_usd": 0.0},
        "personal": {"kind": "claude", "fetched_at": 7, "last_outcome": "ok", "windows": {
            "limit:weekly_all": {"label": "Weekly", "model": null, "percent": 72.0, "resets_at": RESET_MS},
            "limit:weekly_scoped:fable": {"label": "Weekly · Fable", "model": "fable", "percent": 54.0, "resets_at": RESET_MS},
            "seven_day": {"label": "Weekly", "model": null, "percent": 72.0, "resets_at": RESET_MS}}},
        "spare": {"kind": "claude", "fetched_at": 9, "windows": {
            "limit:weekly_all": {"label": "Weekly", "model": null, "percent": 5.0, "resets_at": RESET_MS}}},
        "tools": {"kind": "codex", "fetched_at": 9, "windows": {
            "window_43200m": {"label": "30-day", "model": null, "percent": 0.0, "resets_at": 1_797_882_900_000_i64}}}}})
}

#[test]
fn should_read_samples_when_the_feed_lists_connections() {
    let samples = feed_samples(&feed_v2());
    let ids: Vec<_> = samples.iter().map(Sample::id).collect();
    assert_eq!(
        ids,
        [
            "claude:weekly_all",
            "claude:weekly_scoped:fable",
            "codex:window_43200m"
        ]
    );
    assert_eq!((samples[0].at, samples[0].percent), (7, 72.0));
    assert_eq!(samples[1].model.as_deref(), Some("fable"));
    assert_eq!(samples[1].resets_at, Some(RESET_MS));
    assert_eq!((samples[2].at, samples[2].label.as_str()), (9, "30-day"));
}

#[test]
fn should_warn_when_the_feed_yields_no_windows() {
    let path = common::scratch(format!("switchboard-plan-feed-{}.json", std::process::id()));
    let old = json!({"version": 1, "claude": {"fetched_at": 7, "windows": {
        "limit:weekly_all": {"label": "Weekly", "percent": 72.0}}}});
    std::fs::write(&path, old.to_string()).unwrap();
    let warning = read_feed(&path).unwrap_err();
    assert!(warning.ends_with("lists no windows"), "{warning}");
    std::fs::write(&path, "{").unwrap();
    assert!(read_feed(&path).unwrap_err().contains("unreadable"));
    std::fs::write(&path, feed_v2().to_string()).unwrap();
    assert_eq!(read_feed(&path).unwrap().len(), 3);
}

#[tokio::test]
async fn should_not_poll_the_provider_when_a_plan_file_is_configured() {
    use std::time::Duration;
    let root = common::scratch(format!("switchboard-plan-source-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("credentials.json"),
        r#"{"claudeAiOauth": {"accessToken": "token"}}"#,
    )
    .unwrap();
    std::fs::write(root.join("feed.json"), feed_v2().to_string()).unwrap();
    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut env = common::env::lock();
    // SAFETY: this binary reads the environment only through std.
    unsafe {
        env.set(
            "SWITCHBOARD_PLAN_URL",
            format!("http://{}/", provider.local_addr().unwrap()),
        );
        env.set(
            "SWITCHBOARD_CLAUDE_CREDENTIALS",
            root.join("credentials.json"),
        );
        env.set("CODEX_HOME", root.join("codex"));
    }
    let history = root.join("history.sqlite");
    let saved = async {
        while switchboard::history::read_plan_file(&history, 0, 100).len() < 3 {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    tokio::select! {
        _ = poll(history.clone(), Some(root.join("feed.json"))) => unreachable!(),
        saved = tokio::time::timeout(Duration::from_secs(10), saved) => saved.expect("the feed is saved"),
    }
    assert!(
        tokio::time::timeout(Duration::ZERO, provider.accept())
            .await
            .is_err()
    );
    // Without a file the same listener is asked, so the check above can fail.
    tokio::select! {
        _ = poll(history.clone(), None) => unreachable!(),
        asked = tokio::time::timeout(Duration::from_secs(10), provider.accept()) => assert!(asked.is_ok()),
    }
}
