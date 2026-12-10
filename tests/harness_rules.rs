mod common;
use common::imports::rust_files;
use std::fs;
use std::path::Path;
use switchboard::harness::{Harness, HarnessRules, HookMarker, Setup, Source, ToolRunner};

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn catch_all(pattern: &str) -> bool {
    let inner = pattern
        .strip_prefix("Some(")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or(pattern);
    inner.bytes().all(|b| b == b'_' || b.is_ascii_lowercase())
}

// Line numbers of catch-all arms in a `match` that has an arm naming a `Harness` variant.
fn wildcard_arms(source: &str) -> Vec<usize> {
    let lines: Vec<&str> = source.lines().collect();
    let mut found = Vec::new();
    for (start, line) in lines.iter().enumerate() {
        if !line.contains("match ") || !line.trim_end().ends_with('{') {
            continue;
        }
        let depth = indent(line);
        let arms: Vec<(usize, &str)> = lines[start + 1..]
            .iter()
            .enumerate()
            .take_while(|(_, line)| line.trim().is_empty() || indent(line) > depth)
            .filter(|(_, line)| indent(line) == depth + 4)
            .filter_map(|(at, line)| {
                let pattern = line.split_once("=>")?.0;
                let pattern = pattern.split_once(" if ").map_or(pattern, |(head, _)| head);
                Some((start + at + 2, pattern.trim()))
            })
            .collect();
        if arms
            .iter()
            .any(|(_, pattern)| pattern.contains("Harness::"))
        {
            found.extend(arms.iter().filter(|(_, p)| catch_all(p)).map(|(n, _)| *n));
        }
    }
    found
}

#[test]
fn should_find_no_wildcard_arm_when_scanning_matches_on_harness() {
    let mut files = Vec::new();
    rust_files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    assert!(!files.is_empty());
    let mut found = Vec::new();
    for file in files {
        for line in wildcard_arms(&fs::read_to_string(&file).unwrap()) {
            found.push(format!("{}:{line}", file.display()));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_flag_the_arm_when_a_harness_match_ends_in_an_underscore() {
    let source = "    let turn = match harness {\n        Harness::Claude => claude_turn,\n        _ => return None,\n    };";
    assert_eq!(wildcard_arms(source), vec![3]);
}

#[test]
fn should_flag_the_arm_when_an_optional_harness_match_has_some_underscore() {
    let source = "match harness {\n    Some(Harness::Claude | Harness::Codex) => Route::Plan,\n    Some(_) => Route::Metered,\n    None => Route::Plan,\n}";
    assert_eq!(wildcard_arms(source), vec![3]);
}

#[test]
fn should_flag_the_arm_when_a_harness_match_binds_the_rest_to_a_name() {
    let source = "match harness {\n    switchboard::Harness::Codex => live(key),\n    other => other.still_live(key),\n}";
    assert_eq!(wildcard_arms(source), vec![3]);
}

#[test]
fn should_flag_the_arm_when_a_guarded_harness_arm_falls_through_to_an_underscore() {
    let source = "match self {\n    Harness::Claude if script.contains(\"x\") => {\n        Some(script.clone())\n    }\n    Harness::Pi => Some(script.clone()),\n    _ => None,\n}";
    assert_eq!(wildcard_arms(source), vec![6]);
}

#[test]
fn should_flag_only_the_inner_arm_when_a_harness_match_is_nested() {
    let source = "match evidence {\n    Evidence::Hook(_) => \"hook\",\n    Evidence::Link => match harness {\n        Some(Harness::External(_)) => \"provider_claim\",\n        _ => \"session_file\",\n    },\n}";
    assert_eq!(wildcard_arms(source), vec![5]);
}

#[test]
fn should_not_flag_the_arm_when_the_match_is_exhaustive_or_not_on_a_harness() {
    let exhaustive = "match harness {\n    Some(Harness::Claude) => 1,\n    Some(Harness::Pi | Harness::External(_)) | None => 2,\n}";
    assert!(wildcard_arms(exhaustive).is_empty());
    let number = "let harness = match harness {\n    0 => Harness::Claude,\n    _ => return Err(invalid()),\n};";
    assert!(wildcard_arms(number).is_empty());
    let guard = "match found {\n    Some((found, _)) if found == Harness::External(source) => tty,\n    Some(_) => return None,\n    None => 0,\n}";
    assert!(wildcard_arms(guard).is_empty());
}

#[test]
fn should_keep_every_rule_unchanged_when_reading_the_table_for_each_harness() {
    let external = Harness::External(Source::parse("aider").unwrap());
    for harness in Harness::ALL.into_iter().chain([external]) {
        let rules = match harness {
            Harness::Claude => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: true,
                wakes: true,
                batch_verbs: &["mcp", "doctor", "update", "install", "daemon"],
                interactive_flags: &["-p", "--print"],
                user_input_tools: &["AskUserQuestion", "ExitPlanMode"],
                tool_runner: Some(ToolRunner::Snapshot),
                session_env: Some("CLAUDE_CODE_SESSION_ID"),
                roots_by_cwd: true,
                transcript_scan: true,
                metered: false,
                setup: Some(Setup {
                    label: "Claude Code",
                    config_dir: ".claude",
                    hook: HookMarker::Contains(".claude/settings.json", "switchboard-hook"),
                }),
            },
            Harness::Codex => HarnessRules {
                binds_on_closing_hook: false,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[
                    "exec",
                    "review",
                    "login",
                    "logout",
                    "mcp",
                    "mcp-server",
                    "doctor",
                    "app-server",
                ],
                interactive_flags: &[],
                user_input_tools: &["request_user_input"],
                tool_runner: None,
                session_env: Some("CODEX_THREAD_ID"),
                roots_by_cwd: false,
                transcript_scan: true,
                metered: false,
                setup: Some(Setup {
                    label: "Codex",
                    config_dir: ".codex",
                    hook: HookMarker::Contains(".codex/hooks.json", "switchboard-hook"),
                }),
            },
            Harness::Pi => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[],
                interactive_flags: &[],
                user_input_tools: &[],
                tool_runner: Some(ToolRunner::Script),
                session_env: Some("PI_SESSION_ID"),
                roots_by_cwd: true,
                transcript_scan: true,
                metered: true,
                setup: Some(Setup {
                    label: "Pi",
                    config_dir: ".pi",
                    hook: HookMarker::Exists(".pi/agent/extensions/switchboard.ts"),
                }),
            },
            Harness::Opencode => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[
                    "upgrade",
                    "update",
                    "uninstall",
                    "acp",
                    "api",
                    "debug",
                    "auth",
                    "mcp",
                    "plugin",
                    "models",
                    "stats",
                    "run",
                    "session",
                    "service",
                    "reload",
                    "machine",
                    "pair",
                    "serve",
                ],
                interactive_flags: &[],
                user_input_tools: &[],
                tool_runner: None,
                session_env: Some("OPENCODE_SESSION_ID"),
                roots_by_cwd: true,
                transcript_scan: false,
                metered: true,
                setup: None,
            },
            Harness::External(_) => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[],
                interactive_flags: &[],
                user_input_tools: &[],
                tool_runner: None,
                session_env: None,
                roots_by_cwd: true,
                transcript_scan: false,
                metered: true,
                setup: None,
            },
        };
        assert_eq!(harness.rules(), rules, "{}", harness.name());
    }
}

#[test]
fn should_list_the_session_variables_in_table_order_when_asked_for_them() {
    let names: Vec<_> = Harness::session_envs().collect();
    assert_eq!(
        names,
        vec![
            ("CLAUDE_CODE_SESSION_ID", Harness::Claude),
            ("CODEX_THREAD_ID", Harness::Codex),
            ("PI_SESSION_ID", Harness::Pi),
            ("OPENCODE_SESSION_ID", Harness::Opencode),
        ]
    );
}
