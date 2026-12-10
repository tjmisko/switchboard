mod common;
use common::imports::rust_files;
use std::fs;
use std::path::PathBuf;

const SECRET_SUFFIXES: [&str; 3] = ["_KEY", "_TOKEN", "_SECRET"];
const BACKEND_FLAGS: [&str; 3] = [
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

fn code(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn env_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

// Every run between two quotes, so an escaped quote cannot hide the literals after it.
fn literals(source: &str) -> Vec<String> {
    let code = code(source);
    let parts: Vec<&str> = code.split('"').collect();
    parts[1..parts.len().saturating_sub(1).max(1)]
        .iter()
        .filter(|text| env_name(text))
        .map(|text| text.to_string())
        .collect()
}

// Names that look like a secret. Any such literal could reach an environment lookup.
fn secret_names(source: &str) -> Vec<String> {
    literals(source)
        .into_iter()
        .filter(|name| {
            SECRET_SUFFIXES
                .iter()
                .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
        })
        .collect()
}

fn lists_environment(source: &str) -> bool {
    let code = code(source);
    ["env::vars(", "env::vars_os(", "vars_os()"]
        .iter()
        .any(|call| code.contains(call))
}

fn unlisted_flags(source: &str) -> Vec<String> {
    literals(source)
        .into_iter()
        .filter(|name| {
            name.starts_with("CLAUDE_CODE_USE_") && !BACKEND_FLAGS.contains(&name.as_str())
        })
        .collect()
}

fn sources() -> Vec<(String, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    assert!(!files.is_empty());
    if root.join("build.rs").exists() {
        files.push(root.join("build.rs"));
    }
    files
        .into_iter()
        .map(|file| {
            let source = fs::read_to_string(&file).unwrap();
            (file.display().to_string(), source)
        })
        .collect()
}

#[test]
fn should_find_no_secret_variable_name_when_scanning_the_sources() {
    let found: Vec<_> = sources()
        .iter()
        .flat_map(|(path, source)| {
            secret_names(source)
                .into_iter()
                .map(move |name| format!("{path} names {name}"))
        })
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_find_no_listing_of_the_environment_when_scanning_the_sources() {
    let found: Vec<_> = sources()
        .into_iter()
        .filter(|(_, source)| lists_environment(source))
        .map(|(path, _)| path)
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_name_only_the_backend_flags_when_scanning_the_sources() {
    let found: Vec<_> = sources()
        .iter()
        .flat_map(|(path, source)| {
            unlisted_flags(source)
                .into_iter()
                .map(move |name| format!("{path} names {name}"))
        })
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_flag_a_secret_name_when_it_is_looked_up_or_held_in_a_constant() {
    assert_eq!(
        secret_names("let key = std::env::var(\"ANTHROPIC_API_KEY\").ok();"),
        ["ANTHROPIC_API_KEY"]
    );
    assert_eq!(
        secret_names("std::env::var_os(\"GITHUB_TOKEN\")"),
        ["GITHUB_TOKEN"]
    );
    assert_eq!(
        secret_names("const NAME: &str = \"AWS_SECRET\";\nvar(NAME)"),
        ["AWS_SECRET"]
    );
    assert_eq!(
        secret_names("[(\"OPENAI_API_KEY\", 1), (\"CLAUDE_CODE_OAUTH_TOKEN\", 2)]"),
        ["OPENAI_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"]
    );
    assert_eq!(
        secret_names("let q = '\"'; let s = \"a \\\"b\"; var(\"GH_TOKEN\")"),
        ["GH_TOKEN"]
    );
}

#[test]
fn should_not_flag_a_name_when_it_is_a_comment_a_bare_suffix_or_not_a_secret() {
    assert!(secret_names("// std::env::var(\"ANTHROPIC_API_KEY\")").is_empty());
    assert!(secret_names("std::env::var_os(\"SWITCHBOARD_KEYS\")").is_empty());
    assert!(secret_names("std::env::var(\"CLAUDE_CODE_USE_BEDROCK\")").is_empty());
    assert!(secret_names("value[\"api_key\"]").is_empty());
    assert!(secret_names("let s = \"_KEY\";").is_empty());
    assert!(secret_names("let s = \"Press any KEY\";").is_empty());
}

#[test]
fn should_flag_a_listing_of_the_environment_but_not_a_single_lookup() {
    assert!(lists_environment("for (k, v) in std::env::vars() {}"));
    assert!(lists_environment("std::env::vars_os().count()"));
    assert!(lists_environment("use std::env;\nenv::vars_os()"));
    assert!(!lists_environment("std::env::var(\"HOME\")"));
    assert!(!lists_environment("std::env::var_os(name)"));
    assert!(!lists_environment("// std::env::vars()"));
}

#[test]
fn should_flag_a_claude_flag_when_it_is_not_an_allowed_backend_flag() {
    assert_eq!(
        unlisted_flags("set(\"CLAUDE_CODE_USE_OTHER\")"),
        ["CLAUDE_CODE_USE_OTHER"]
    );
    assert!(unlisted_flags("[(\"CLAUDE_CODE_USE_FOUNDRY\", \"foundry\")]").is_empty());
    assert!(unlisted_flags("[(\"CLAUDE_CODE_USE_BEDROCK\", \"bedrock\")]").is_empty());
    assert!(unlisted_flags("[(\"CLAUDE_CODE_USE_VERTEX\", \"vertex\")]").is_empty());
}
