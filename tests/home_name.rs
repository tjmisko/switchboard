use std::path::Path;
use switchboard::present::fallback_name;

fn name(project: &str, cwd: &str, remote: bool, home: Option<&str>) -> String {
    fallback_name(project, cwd, remote, home.map(Path::new))
}

#[test]
fn should_name_the_project_tilde_when_the_cwd_is_the_home_directory() {
    assert_eq!(
        name("alice", "/home/alice", false, Some("/home/alice")),
        "~"
    );
}

#[test]
fn should_name_the_project_tilde_for_any_account_when_the_cwd_is_that_home() {
    assert_eq!(name("bob", "/Users/bob", false, Some("/Users/bob")), "~");
}

#[test]
fn should_ignore_a_trailing_slash_when_the_cwd_is_the_home_directory() {
    assert_eq!(
        name("alice", "/home/alice/", false, Some("/home/alice")),
        "~"
    );
    assert_eq!(
        name("alice", "/home/alice", false, Some("/home/alice/")),
        "~"
    );
}

#[test]
fn should_keep_the_project_name_when_the_cwd_is_below_home() {
    assert_eq!(
        name(
            "Downloads",
            "/home/alice/Downloads",
            false,
            Some("/home/alice")
        ),
        "Downloads"
    );
}

#[test]
fn should_keep_the_project_name_when_a_sibling_shares_the_home_prefix() {
    assert_eq!(
        name("alice2", "/home/alice2", false, Some("/home/alice")),
        "alice2"
    );
}

#[test]
fn should_keep_the_project_name_when_the_row_is_remote() {
    assert_eq!(
        name("alice", "/home/alice", true, Some("/home/alice")),
        "alice"
    );
}

#[test]
fn should_keep_the_project_name_when_home_is_unknown_or_empty_or_the_cwd_is_empty() {
    assert_eq!(name("alice", "/home/alice", false, None), "alice");
    assert_eq!(name("alice", "/home/alice", false, Some("")), "alice");
    assert_eq!(name("alice", "", false, Some("")), "alice");
}
