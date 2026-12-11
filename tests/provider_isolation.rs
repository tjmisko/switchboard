mod common;
use common::imports::{imports, rust_files};
use std::fs;
use std::path::{Path, PathBuf};

const PROVIDERS: [&str; 4] = ["claude", "codex", "pi", "opencode"];

// Shared modules that choose a provider by harness.
const DISPATCHERS: [&str; 8] = [
    "src/adapter.rs",
    "src/backfill.rs",
    "src/cli.rs",
    "src/lib.rs",
    "src/main.rs",
    "src/plan.rs",
    "src/scan.rs",
    "src/summary.rs",
];

// Claude Code transcript and hook shapes.
const CLAUDE_MARKERS: [&str; 14] = [
    "toolUseResult",
    "SubagentHandback",
    "ai-title",
    "queue-operation",
    "\"agent-",
    ".meta.json",
    "cache_creation_input_tokens",
    "background_tasks",
    "session_crons",
    "is_interrupt",
    "\"rate_limit\"",
    "billing_error",
    "subagents/",
    "AskUserQuestion",
];

// Native hook names; the shared parser takes only neutral ones.
const NATIVE_HOOK_NAMES: [&str; 13] = [
    "UserPromptSubmit",
    "Stop",
    "StopFailure",
    "Interrupt",
    "PermissionRequest",
    "PermissionDenied",
    "PermissionResolved",
    "PreToolUse",
    "PostToolUse",
    "PostToolUseFailure",
    "SubagentStart",
    "SubagentStop",
    "Notification",
];

// The rules table lists each harness's names by design.
const PER_HARNESS_DATA: [&str; 1] = ["src/harness.rs"];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn relative(path: &Path) -> String {
    path.strip_prefix(root())
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn owner(path: &str) -> Option<&'static str> {
    PROVIDERS.into_iter().find(|provider| {
        path == format!("src/{provider}.rs") || path.starts_with(&format!("src/{provider}/"))
    })
}

fn sources() -> Vec<(String, String)> {
    let mut files = Vec::new();
    rust_files(&root().join("src"), &mut files);
    assert!(!files.is_empty());
    files
        .into_iter()
        .map(|file| (relative(&file), fs::read_to_string(&file).unwrap()))
        .collect()
}

fn code(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn provider_imports(source: &str) -> Vec<String> {
    let mut found: Vec<String> = ["crate::", "switchboard::"]
        .into_iter()
        .flat_map(|root| imports(source, root))
        .filter(|head| PROVIDERS.contains(&head.as_str()))
        .collect();
    found.dedup();
    found
}

fn shared_violations(path: &str, source: &str) -> Vec<String> {
    if owner(path).is_some() || DISPATCHERS.contains(&path) {
        return Vec::new();
    }
    provider_imports(source)
}

fn cross_violations(path: &str, source: &str) -> Vec<String> {
    let Some(own) = owner(path) else {
        return Vec::new();
    };
    provider_imports(source)
        .into_iter()
        .filter(|provider| provider != own)
        .collect()
}

fn markers(path: &str, source: &str) -> Vec<&'static str> {
    if owner(path).is_some() || PER_HARNESS_DATA.contains(&path) {
        return Vec::new();
    }
    let code = code(source);
    CLAUDE_MARKERS
        .into_iter()
        .filter(|marker| code.contains(marker))
        .collect()
}

fn native_hook_names(source: &str) -> Vec<&'static str> {
    let code = code(source);
    NATIVE_HOOK_NAMES
        .into_iter()
        .filter(|name| code.contains(&format!("\"{name}\"")))
        .collect()
}

fn names_wf(source: &str) -> bool {
    code(source).contains("\"wf_")
}

#[test]
fn should_find_no_provider_import_when_scanning_shared_modules() {
    let found: Vec<_> = sources()
        .iter()
        .flat_map(|(path, source)| {
            shared_violations(path, source)
                .into_iter()
                .map(move |provider| format!("{path} imports {provider}"))
        })
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_find_no_import_of_another_provider_when_scanning_provider_modules() {
    let found: Vec<_> = sources()
        .iter()
        .flat_map(|(path, source)| {
            cross_violations(path, source)
                .into_iter()
                .map(move |provider| format!("{path} imports {provider}"))
        })
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_find_no_claude_format_marker_when_scanning_shared_modules() {
    let found: Vec<_> = sources()
        .iter()
        .flat_map(|(path, source)| {
            markers(path, source)
                .into_iter()
                .map(move |marker| format!("{path} names {marker}"))
        })
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_name_wf_run_ids_only_in_claude_when_scanning_shared_modules() {
    let found: Vec<_> = sources()
        .into_iter()
        .filter(|(path, source)| owner(path) != Some("claude") && names_wf(source))
        .map(|(path, _)| path)
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_flag_a_provider_when_a_shared_file_imports_one() {
    assert_eq!(
        shared_violations(
            "src/hook/emit.rs",
            "use crate::{claude::tasks::parse_all, wire};"
        ),
        vec!["claude"]
    );
    assert_eq!(
        shared_violations("src/limit.rs", "crate::claude::limit(e, m)"),
        vec!["claude"]
    );
    assert_eq!(
        shared_violations("src/history/rebuild.rs", "use crate::pi::rebuild;"),
        vec!["pi"]
    );
    assert_eq!(
        shared_violations("src/bin/tool.rs", "switchboard::codex::run()"),
        vec!["codex"]
    );
}

#[test]
fn should_allow_provider_imports_when_the_file_is_a_dispatcher_or_the_provider_itself() {
    let source = "use crate::claude::scan::State;";
    assert!(shared_violations("src/scan.rs", source).is_empty());
    assert!(shared_violations("src/claude/rebuild.rs", source).is_empty());
    assert!(shared_violations("src/claude.rs", source).is_empty());
}

#[test]
fn should_flag_another_provider_when_a_provider_module_imports_it() {
    assert_eq!(
        cross_violations("src/pi/mod.rs", "use crate::claude::transcript::slim;"),
        vec!["claude"]
    );
    assert!(cross_violations("src/pi/scan.rs", "use crate::pi::marks;").is_empty());
    assert!(cross_violations("src/pinned.rs", "use crate::claude::x;").is_empty());
}

#[test]
fn should_flag_a_claude_marker_when_shared_code_names_one_outside_a_comment() {
    let source = "// toolUseResult\nlet id = value[\"toolUseResult\"][\"agentId\"];";
    assert_eq!(markers("src/transcript.rs", source), vec!["toolUseResult"]);
    assert!(markers("src/transcript.rs", "// toolUseResult only here").is_empty());
    assert!(markers("src/claude/transcript.rs", source).is_empty());
}

#[test]
fn should_flag_a_wf_literal_when_it_is_outside_a_comment() {
    assert!(names_wf("if id.starts_with(\"wf_\") {}"));
    assert!(!names_wf("// a \"wf_\" run"));
}

#[test]
fn should_find_no_native_hook_name_when_scanning_the_shared_hook_parser() {
    let source = fs::read_to_string(root().join("src/hook.rs")).unwrap();
    let found = native_hook_names(&source);
    assert!(found.is_empty(), "src/hook.rs names {found:?}");
}

#[test]
fn should_list_every_aliased_name_as_native_when_a_provider_adds_an_alias() {
    use switchboard::{Harness, adapter::hook_aliases};
    for harness in [
        Harness::Claude,
        Harness::Codex,
        Harness::Pi,
        Harness::Opencode,
    ] {
        for (native, _) in hook_aliases(harness) {
            assert!(NATIVE_HOOK_NAMES.contains(native), "{native}");
        }
    }
}

#[test]
fn should_flag_a_native_hook_name_when_it_is_a_quoted_literal_outside_a_comment() {
    assert_eq!(
        native_hook_names("let a = match e { \"PreToolUse\" => 1, \"Stop\" => 2 };"),
        vec!["Stop", "PreToolUse"]
    );
    assert_eq!(
        native_hook_names("\"SubagentStart\" | \"StopFailure\" | \"UserPromptSubmit\""),
        vec!["UserPromptSubmit", "StopFailure", "SubagentStart"]
    );
    assert!(native_hook_names("// \"PreToolUse\" was the old name").is_empty());
    assert!(native_hook_names("\"RunInterrupted\" | \"ToolStart\" | \"RunEnd\"").is_empty());
    assert!(native_hook_names("let stop = PreToolUse;").is_empty());
}
