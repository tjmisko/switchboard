use std::path::Path;
use switchboard::{
    Harness,
    config::resolve_pricing,
    model::events::Usage,
    pricing::{Billing, Route, Session, route},
    process::ProcessKey,
};

fn usage(model: &str, provider: Option<&str>, cost_micros: Option<u64>) -> Usage {
    Usage {
        at: 1,
        key: ProcessKey {
            pid: 1,
            starttime: 1,
            boot: 1,
        }
        .into(),
        session: "s".into(),
        message: "m".into(),
        child: None,
        model: model.into(),
        provider: provider.map(String::from),
        tokens: [1, 0, 0, 0],
        cost_micros,
    }
}

fn billing(text: &str) -> Vec<Billing> {
    resolve_pricing(Some(text)).unwrap().billing
}

fn routed(billing: &[Billing], harness: Harness, cwd: Option<&str>) -> Route {
    let session = Session {
        harness: Some(harness),
        cwd: cwd.map(Path::new),
        provider: None,
    };
    route(billing, &session, &usage("claude-opus-5-5", None, None))
}

fn rejection(text: &str) -> String {
    resolve_pricing(Some(text)).unwrap_err().to_string()
}

#[test]
fn should_route_by_the_harness_default_when_nothing_is_configured() {
    assert_eq!(routed(&[], Harness::Claude, None), Route::Plan);
    assert_eq!(routed(&[], Harness::Codex, None), Route::Plan);
    assert_eq!(routed(&[], Harness::Pi, None), Route::Metered);
    assert_eq!(routed(&[], Harness::Opencode, None), Route::Metered);
}

#[test]
fn should_route_a_session_with_no_known_harness_by_whether_it_reported_a_cost() {
    let session = Session::default();
    assert_eq!(
        route(&[], &session, &usage("m", None, Some(5))),
        Route::Metered
    );
    assert_eq!(route(&[], &session, &usage("m", None, None)), Route::Plan);
}

#[test]
fn should_route_claude_as_metered_when_the_session_provider_is_a_cloud_backend() {
    for (provider, want) in [
        (Some("bedrock"), Route::Metered),
        (Some("vertex"), Route::Metered),
        (Some("anthropic"), Route::Plan),
        (Some("foundry"), Route::Metered),
        (None, Route::Plan),
    ] {
        let session = Session {
            harness: Some(Harness::Claude),
            cwd: None,
            provider,
        };
        let report = usage("claude-opus-5-5", None, None);
        assert_eq!(route(&[], &session, &report), want, "{provider:?}");
    }
}

#[test]
fn should_route_claude_as_metered_when_the_model_id_is_a_bedrock_or_vertex_id() {
    let session = Session {
        harness: Some(Harness::Claude),
        ..Session::default()
    };
    for (model, want) in [
        ("us.anthropic.claude-opus-5-5-v1:0", Route::Metered),
        ("anthropic.claude-sonnet-5-5-20261001-v1:0", Route::Metered),
        ("claude-opus-5-5@20261001", Route::Metered),
        ("Claude-Opus-5-5@20261001", Route::Metered),
        ("claude-opus-5-5", Route::Plan),
        ("claude-opus-5-5-20261001", Route::Plan),
        ("anthropic/claude-opus-5.5", Route::Plan),
        ("gpt-x@2026", Route::Plan),
    ] {
        let report = usage(model, None, None);
        assert_eq!(route(&[], &session, &report), want, "{model}");
    }
}

#[test]
fn should_route_by_the_usage_provider_before_the_session_provider() {
    let session = Session {
        harness: Some(Harness::Claude),
        cwd: None,
        provider: Some("anthropic"),
    };
    let report = usage("claude-opus-5-5", Some("bedrock"), None);
    assert_eq!(route(&[], &session, &report), Route::Metered);
}

#[test]
fn should_not_apply_claude_backend_rules_when_the_harness_is_codex() {
    let session = Session {
        harness: Some(Harness::Codex),
        cwd: None,
        provider: Some("bedrock"),
    };
    let report = usage("us.anthropic.claude-opus-5-5-v1:0", None, None);
    assert_eq!(route(&[], &session, &report), Route::Plan);
}

#[test]
fn should_route_by_the_harness_line_when_it_has_no_directory() {
    let lines = billing("billing metered claude\nbilling metered codex\n");
    assert_eq!(routed(&lines, Harness::Claude, None), Route::Metered);
    assert_eq!(
        routed(&lines, Harness::Codex, Some("/home/user/a")),
        Route::Metered
    );
    assert_eq!(routed(&lines, Harness::Pi, None), Route::Metered);
    let lines = billing("billing plan pi\n");
    assert_eq!(routed(&lines, Harness::Pi, None), Route::Plan);
    assert_eq!(routed(&lines, Harness::Claude, None), Route::Plan);
}

#[test]
fn should_pick_the_longest_matching_directory_when_directories_are_nested() {
    let lines = billing(
        "billing plan claude /home/user/work/client/personal\n\
         billing metered claude /home/user/work\n\
         billing plan claude\n",
    );
    let at = |cwd| routed(&lines, Harness::Claude, Some(cwd));
    assert_eq!(at("/home/user/work"), Route::Metered);
    assert_eq!(at("/home/user/work/client"), Route::Metered);
    assert_eq!(at("/home/user/work/client/personal"), Route::Plan);
    assert_eq!(at("/home/user/work/client/personal/src"), Route::Plan);
    assert_eq!(at("/home/user"), Route::Plan);
    assert_eq!(routed(&lines, Harness::Claude, None), Route::Plan);
}

#[test]
fn should_not_match_a_sibling_directory_that_shares_a_prefix() {
    let lines = billing("billing metered claude /home/user/work\n");
    let at = |cwd| routed(&lines, Harness::Claude, Some(cwd));
    assert_eq!(at("/home/user/workshop"), Route::Plan);
    assert_eq!(at("/home/user/work-old/x"), Route::Plan);
    assert_eq!(at("/home/user/work/x"), Route::Metered);
}

#[test]
fn should_match_a_directory_written_with_a_trailing_slash() {
    let lines = billing("billing metered codex /home/user/work/\n");
    let at = |cwd| routed(&lines, Harness::Codex, Some(cwd));
    assert_eq!(at("/home/user/work"), Route::Metered);
    assert_eq!(at("/home/user/work/"), Route::Metered);
    assert_eq!(at("/home/user/work/sub"), Route::Metered);
    assert_eq!(at("/home/user/workx"), Route::Plan);
}

#[test]
fn should_match_directories_only_for_their_own_harness() {
    let lines = billing("billing metered codex /home/user/work\n");
    assert_eq!(
        routed(&lines, Harness::Claude, Some("/home/user/work")),
        Route::Plan
    );
}

#[test]
fn should_let_a_billing_line_override_the_backend_flag_and_model_id() {
    let lines = billing("billing plan claude /home/user/personal\n");
    let session = Session {
        harness: Some(Harness::Claude),
        cwd: Some(Path::new("/home/user/personal")),
        provider: Some("bedrock"),
    };
    let report = usage("us.anthropic.claude-opus-5-5-v1:0", None, None);
    assert_eq!(route(&lines, &session, &report), Route::Plan);
    let elsewhere = Session {
        cwd: Some(Path::new("/home/user/other")),
        ..session
    };
    assert_eq!(route(&lines, &elsewhere, &report), Route::Metered);
}

#[test]
fn should_parse_billing_lines_with_comments_and_an_external_harness() {
    let lines = billing(
        "billing metered claude  # work account\n\
         billing plan codex /home/user/personal\n\
         billing plan aider\n",
    );
    assert_eq!(lines.len(), 3);
    assert_eq!(
        (lines[0].route, lines[0].harness, lines[0].dir.as_deref()),
        (Route::Metered, Harness::Claude, None)
    );
    assert_eq!(
        (lines[1].route, lines[1].harness, lines[1].dir.as_deref()),
        (
            Route::Plan,
            Harness::Codex,
            Some(Path::new("/home/user/personal"))
        )
    );
    assert_eq!(lines[2].harness.name(), "aider");
}

#[test]
fn should_reject_a_billing_line_when_the_route_is_unknown() {
    for text in [
        "billing api claude\n",
        "billing Metered claude\n",
        "billing off claude\n",
    ] {
        let error = rejection(text);
        assert!(
            error.contains("line 1: billing route must be plan or metered"),
            "{text}: {error}"
        );
    }
}

#[test]
fn should_reject_a_billing_line_when_the_harness_is_unknown() {
    for text in [
        "billing metered Claude\n",
        "billing metered claude.code\n",
        "billing metered a-name-that-is-longer-than-thirty-two-bytes\n",
    ] {
        let error = rejection(text);
        assert!(
            error.contains("line 1: billing names an unknown harness"),
            "{text}: {error}"
        );
    }
}

#[test]
fn should_reject_a_billing_line_when_the_shape_or_directory_is_bad() {
    for text in [
        "billing\n",
        "billing metered\n",
        "billing metered claude /a /b\n",
    ] {
        let error = rejection(text);
        assert!(
            error.contains("line 1: billing needs a route, a harness"),
            "{text}: {error}"
        );
    }
    for text in [
        "billing metered claude work\n",
        "billing metered claude ~/work\n",
    ] {
        let error = rejection(text);
        assert!(
            error.contains("line 1: billing needs an absolute directory"),
            "{text}: {error}"
        );
    }
}

#[test]
fn should_reject_a_second_billing_line_for_the_same_harness_and_directory() {
    let error = rejection("billing metered claude\nbilling plan claude\n");
    assert!(
        error.contains("line 2: billing for claude is set twice"),
        "{error}"
    );
    let error =
        rejection("billing metered claude /home/user/a\nbilling plan claude /home/user/a/\n");
    assert!(
        error.contains("line 2: billing for claude in /home/user/a/ is set twice"),
        "{error}"
    );
    let fine = "billing metered claude /home/user/a\nbilling plan claude /home/user/b\n\
                billing plan codex /home/user/a\nbilling plan claude\n";
    assert_eq!(billing(fine).len(), 4);
}

#[test]
fn should_read_pricing_on_by_default_and_off_only_when_set() {
    assert!(!resolve_pricing(None).unwrap().off);
    assert!(!resolve_pricing(Some("pricing on\n")).unwrap().off);
    assert!(
        resolve_pricing(Some("pricing off  # no costs\n"))
            .unwrap()
            .off
    );
    assert!(!resolve_pricing(Some("prices off\n")).unwrap().off);
}

#[test]
fn should_reject_a_pricing_line_when_the_value_is_not_on_or_off() {
    for text in ["pricing\n", "pricing no\n", "pricing Off\n"] {
        let error = rejection(text);
        assert!(
            error.contains("line 1: pricing must be on or off"),
            "{text}: {error}"
        );
    }
    let error = rejection("pricing off\npricing on\n");
    assert!(error.contains("line 2: pricing is set twice"), "{error}");
}
