mod common;

use switchboard::readme::{self, parse};
use std::path::Path;

const SWITCHBOARD: &str = "---\nname: switchboard\ncanonical: Switchboard\nshort: sb\naliases:\n  - switchboard\n---\n\n# Switchboard\n";

#[test]
fn should_read_every_field_when_aliases_are_a_block_list() {
    let fm = parse(SWITCHBOARD).unwrap();
    assert_eq!(fm.name.as_deref(), Some("switchboard"));
    assert_eq!(fm.canonical.as_deref(), Some("Switchboard"));
    assert_eq!(fm.short.as_deref(), Some("sb"));
    assert_eq!(fm.aliases, ["switchboard"]);
}

#[test]
fn should_read_aliases_when_they_are_an_inline_list() {
    let fm = parse("---\ncanonical: Widgets\naliases: [Harbor, \"Project Harbor\"]\n---\n").unwrap();
    assert_eq!(fm.aliases, ["Harbor", "Project Harbor"]);
}

#[test]
fn should_strip_quotes_and_trailing_comments_when_values_have_them() {
    let fm = parse("---\ncanonical: 'Widgets' # nice name\nshort: wdgt # chip\n---\n").unwrap();
    assert_eq!(fm.canonical.as_deref(), Some("Widgets"));
    assert_eq!(fm.short.as_deref(), Some("wdgt"));
}

#[test]
fn should_keep_reading_keys_when_a_block_list_is_followed_by_another_key() {
    let fm = parse("---\naliases:\n  - a\n  - b\nshort: s\n---\n").unwrap();
    assert_eq!(fm.aliases, ["a", "b"]);
    assert_eq!(fm.short.as_deref(), Some("s"));
}

#[test]
fn should_ignore_unknown_and_nested_keys_when_they_appear() {
    let fm = parse("---\ntags: x\nother:\n  short: no\ncanonical: C\n---\n").unwrap();
    assert_eq!(fm.short, None);
    assert_eq!(fm.canonical.as_deref(), Some("C"));
}

#[test]
fn should_return_nothing_when_there_is_no_frontmatter() {
    for text in ["", "# Title\n", "---\ncanonical: C\n", "---\n---\n", "---\ntags: x\n---\n", "text\n---\ncanonical: C\n---\n"] {
        assert_eq!(parse(text), None, "{text:?}");
    }
}

#[test]
fn should_parse_when_the_file_has_a_byte_order_mark_or_crlf_endings() {
    let fm = parse("\u{feff}---\r\ncanonical: C\r\n---\r\n").unwrap();
    assert_eq!(fm.canonical.as_deref(), Some("C"));
}

#[test]
fn should_strip_control_characters_and_cap_length_when_values_are_hostile() {
    let long = "x".repeat(500);
    let fm = parse(&format!("---\ncanonical: a\u{1b}[31mb\nshort: {long}\n---\n")).unwrap();
    assert_eq!(fm.canonical.as_deref(), Some("a[31mb"));
    assert_eq!(fm.short.unwrap().chars().count(), 128);
}

#[test]
fn should_cap_the_alias_count_when_a_list_is_huge() {
    let items: String = (0..200).map(|i| format!("  - a{i}\n")).collect();
    let fm = parse(&format!("---\naliases:\n{items}---\n")).unwrap();
    assert_eq!(fm.aliases.len(), 32);
}

#[test]
fn should_find_the_readme_in_an_ancestor_and_reload_when_it_changes() {
    let root = common::scratch(format!("switchboard-readme-{}", std::process::id()));
    let deep = root.join("src/deep");
    std::fs::create_dir_all(&deep).unwrap();
    assert_eq!(readme::find(&deep).and_then(|f| f.canonical), None);
    std::fs::write(root.join("README.md"), SWITCHBOARD).unwrap();
    assert_eq!(readme::find(&deep).unwrap().canonical.as_deref(), Some("Switchboard"));
    std::fs::write(root.join("README.md"), "---\ncanonical: Other\n---\n").unwrap();
    std::fs::File::options().write(true).open(root.join("README.md")).unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    assert_eq!(readme::find(&deep).unwrap().canonical.as_deref(), Some("Other"));
}

#[test]
fn should_skip_a_readme_without_frontmatter_and_use_the_next_ancestor() {
    let root = common::scratch(format!("switchboard-readme-skip-{}", std::process::id()));
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(root.join("README.md"), "---\ncanonical: Outer\n---\n").unwrap();
    std::fs::write(sub.join("README.md"), "# plain\n").unwrap();
    assert_eq!(readme::find(Path::new(&sub)).unwrap().canonical.as_deref(), Some("Outer"));
}
