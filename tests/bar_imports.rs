mod common;
use common::imports::{imports, rust_files};
use std::fs;
use std::path::Path;

const READER: [&str; 4] = ["bar", "present", "config", "process"];
const BAR_USERS: [&str; 3] = ["bar", "board", "cli.rs"];

// `file` is relative to src. A bar may also name the status a row carries.
fn violations(file: &Path, source: &str) -> Vec<String> {
    let top = file.iter().next().unwrap().to_str().unwrap();
    if top == "bar" {
        let source = [
            "model::status::{Status, Tone}",
            "model::status::Status",
            "model::status::Tone",
        ]
        .iter()
        .fold(source.to_owned(), |source, allowed| {
            source.replace(allowed, "")
        });
        return imports(&source, "crate::")
            .into_iter()
            .filter(|head| !head.is_empty() && !READER.contains(&head.as_str()))
            .collect();
    }
    if BAR_USERS.contains(&top) {
        return Vec::new();
    }
    ["crate::", "switchboard::"]
        .iter()
        .flat_map(|root| imports(source, root))
        .filter(|head| head == "bar")
        .collect()
}

#[test]
fn should_find_no_violation_when_scanning_the_source_tree() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    assert!(files.iter().any(|file| file.starts_with(src.join("bar"))));
    let mut found = Vec::new();
    for file in files {
        let name = file.strip_prefix(&src).unwrap();
        for head in violations(name, &fs::read_to_string(&file).unwrap()) {
            found.push(format!("{} imports crate::{head}", file.display()));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_flag_a_bar_import_when_a_file_outside_the_bar_users_names_one() {
    assert_eq!(
        violations(Path::new("feed.rs"), "use crate::bar;"),
        vec!["bar"]
    );
    assert_eq!(
        violations(
            Path::new("feed.rs"),
            "use crate::{present, bar::format::pick};"
        ),
        vec!["bar"]
    );
    assert_eq!(
        violations(
            Path::new("nav/serve.rs"),
            "let x = crate::bar::format::polybar::line(&cells);"
        ),
        vec!["bar"]
    );
    assert_eq!(
        violations(
            Path::new("main.rs"),
            "switchboard::bar::format::summary::bar(&feed)"
        ),
        vec!["bar"]
    );
}

#[test]
fn should_allow_a_bar_import_when_the_file_is_a_bar_user() {
    let source = "use crate::bar::format::polybar;";
    for file in ["cli.rs", "board/mod.rs", "bar/follow.rs"] {
        assert!(violations(Path::new(file), source).is_empty(), "{file}");
    }
}

#[test]
fn should_not_match_a_longer_name_when_a_file_only_starts_like_a_bar_user() {
    assert_eq!(
        violations(Path::new("cli.rs.rs"), "use crate::bar;"),
        vec!["bar"]
    );
    assert_eq!(
        violations(Path::new("boards/mod.rs"), "use crate::bar;"),
        vec!["bar"]
    );
    assert!(
        violations(
            Path::new("feed.rs"),
            "use crate::barrier::X;\nlet bar = crate::present::bar();"
        )
        .is_empty()
    );
}

#[test]
fn should_allow_the_reader_and_the_row_status_when_scanning_a_bar() {
    let source = "use crate::present::{Cell, fit};\nuse crate::{process::ProcessKey, model::status::Status};\nuse crate::config;\nuse crate::model::status::Status;\nuse crate::model::status::Tone;\nuse crate::model::status::{Status, Tone};";
    assert!(violations(Path::new("bar/format/waybar.rs"), source).is_empty());
}

#[test]
fn should_flag_every_other_module_when_a_bar_imports_one() {
    let source = "use crate::{present::Cell, wm::Window, model::switchboard::Switchboard};\nuse crate::model::status::{Status, Tone, Other};\nuse crate::model::live::LiveView;\nuse crate::feed;";
    assert_eq!(
        violations(Path::new("bar/format/pick.rs"), source),
        vec!["wm", "model", "model", "model", "feed"]
    );
}
