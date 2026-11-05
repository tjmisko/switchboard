use switchboard::names::{self, Name, Names};
use std::{fs::File, path::Path, time::{Duration, SystemTime}};

fn fixture() -> Names {
    Names::parse(include_bytes!("fixtures/names/projects.json"))
}

fn resolve(cwd: &str) -> Option<Name> {
    fixture().resolve(Path::new(cwd)).cloned()
}

#[test]
fn should_return_short_and_full_when_cwd_matches_exactly() {
    let name = resolve("/home/user/Projects/switchboard").unwrap();
    assert_eq!(name.short.as_deref(), Some("sb"));
    assert_eq!(name.full.as_deref(), Some("switchboard daemon"));
}

#[test]
fn should_match_a_subdirectory_when_a_parent_is_listed() {
    let name = resolve("/home/user/Projects/switchboard/src").unwrap();
    assert_eq!(name.short.as_deref(), Some("sb"));
}

#[test]
fn should_prefer_the_longest_path_when_rules_nest() {
    let name = resolve("/home/user/Projects/switchboard/.worktrees/feat/x").unwrap();
    assert_eq!(name.short.as_deref(), Some("sb-wt"));
    assert_eq!(name.full, None);
}

#[test]
fn should_not_match_a_sibling_when_only_the_prefix_text_agrees() {
    assert_eq!(resolve("/home/user/Projects/switchboard-other"), None);
}

#[test]
fn should_keep_only_the_given_name_when_one_is_missing() {
    let name = resolve("/home/user/Projects/acme").unwrap();
    assert_eq!(name.short, None);
    assert_eq!(name.full.as_deref(), Some("Acme data webapp"));
}

#[test]
fn should_skip_entries_when_they_are_malformed() {
    assert_eq!(resolve("relative/path"), None);
    assert_eq!(resolve("/home/user/empty"), None);
    assert_eq!(resolve("/home/user/Projects/bad"), None);
}

#[test]
fn should_resolve_nothing_when_the_file_is_not_an_object() {
    for bytes in [&b""[..], b"[]", b"null", b"{", b"\xff\xfe", b"\"x\""] {
        assert_eq!(Names::parse(bytes).resolve(Path::new("/a")), None);
    }
}

#[test]
fn should_strip_control_characters_and_cap_length_when_names_are_long() {
    let long = "x".repeat(500);
    let doc = format!("{{\"/a\": {{\"short\": \"a\\u001b[31mb\", \"full\": \"{long}\"}}}}");
    let name = Names::parse(doc.as_bytes()).resolve(Path::new("/a")).cloned().unwrap();
    assert_eq!(name.short.as_deref(), Some("a[31mb"));
    assert_eq!(name.full.unwrap().chars().count(), 128);
}

#[test]
fn should_tolerate_a_trailing_slash_when_a_key_ends_with_one() {
    let names = Names::parse(br#"{"/a/b/": {"short": "ab"}}"#);
    assert!(names.resolve(Path::new("/a/b")).is_some());
    assert!(names.resolve(Path::new("/a/b/c")).is_some());
}

#[test]
fn should_reload_when_the_file_changes_and_resolve_nothing_when_it_is_missing() {
    let file = std::env::temp_dir().join(format!("switchboard-names-{}.json", std::process::id()));
    let cwd = Path::new("/z/project");
    assert_eq!(names::lookup_in(&file, cwd), None);
    std::fs::write(&file, br#"{"/z": {"short": "one"}}"#).unwrap();
    assert_eq!(names::lookup_in(&file, cwd).unwrap().short.as_deref(), Some("one"));
    std::fs::write(&file, br#"{"/z": {"short": "two"}}"#).unwrap();
    File::options().write(true).open(&file).unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
    assert_eq!(names::lookup_in(&file, cwd).unwrap().short.as_deref(), Some("two"));
    std::fs::remove_file(&file).unwrap();
    assert_eq!(names::lookup_in(&file, cwd), None);
}
