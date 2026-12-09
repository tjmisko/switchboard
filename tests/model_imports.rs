mod common;
use common::imports::{imports, rust_files};
use std::fs;
use std::path::{Path, PathBuf};

const EDGES: [&str; 12] = [
    "wm", "terminal", "nav", "history", "present", "bar", "codex", "claude", "pi", "mux", "board",
    "adapter",
];
const MODEL_FILES: [&str; 9] = [
    "agents",
    "events",
    "ingest",
    "live",
    "location",
    "spans",
    "status",
    "switchboard",
    "tasks",
];

fn edge_imports(source: &str) -> Vec<String> {
    imports(source, "crate::")
        .into_iter()
        .filter(|head| EDGES.contains(&head.as_str()))
        .collect()
}

fn violations(file_name: &str, source: &str) -> Vec<String> {
    edge_imports(source)
        .into_iter()
        .filter(|edge| !(file_name == "ingest.rs" && edge == "history"))
        .collect()
}

fn model_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("model")
}

#[test]
fn should_find_no_edge_imports_when_scanning_the_model_directory() {
    let mut files = Vec::new();
    rust_files(&model_dir(), &mut files);
    assert!(!files.is_empty());
    let mut found = Vec::new();
    for file in files {
        let name = file.file_name().unwrap().to_str().unwrap();
        for edge in violations(name, &fs::read_to_string(&file).unwrap()) {
            found.push(format!("{} imports crate::{edge}", file.display()));
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn should_find_no_edge_imports_when_scanning_the_harness_file() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("harness.rs");
    assert_eq!(
        edge_imports(&fs::read_to_string(file).unwrap()),
        Vec::<String>::new()
    );
}

#[test]
fn should_hold_exactly_the_core_files_when_listing_the_model_directory() {
    for name in MODEL_FILES {
        assert!(
            model_dir().join(format!("{name}.rs")).is_file(),
            "missing {name}.rs"
        );
        let src = fs::read_to_string(model_dir().join("mod.rs")).unwrap();
        assert!(
            src.contains(&format!("pub mod {name};")),
            "mod.rs lacks {name}"
        );
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in MODEL_FILES {
        assert!(
            !src.join(format!("{name}.rs")).exists(),
            "{name}.rs left at the top of src"
        );
    }
}

#[test]
fn should_flag_an_edge_when_a_plain_use_names_one() {
    assert_eq!(edge_imports("use crate::wm::Window;"), vec!["wm"]);
    assert_eq!(
        edge_imports("let x = crate::history::Message::Quit;"),
        vec!["history"]
    );
}

#[test]
fn should_flag_every_edge_when_a_grouped_use_names_several() {
    let source = "use crate::{\n    Harness,\n    terminal::{Pane, Terminal},\n    process::Process,\n    nav::Target,\n};";
    assert_eq!(edge_imports(source), vec!["terminal", "nav"]);
}

#[test]
fn should_flag_an_edge_when_it_is_a_codex_claude_or_present_module() {
    assert_eq!(edge_imports("use crate::codex::Observer;"), vec!["codex"]);
    assert_eq!(edge_imports("use crate::claude::idle;"), vec!["claude"]);
    assert_eq!(edge_imports("use crate::{present::Cell};"), vec!["present"]);
}

#[test]
fn should_allow_sys_and_core_imports_when_scanning_a_source() {
    let source = "use crate::sys::ProcState;\nuse crate::{Harness, Process, harness::Source};\nuse crate::model::status::Status;";
    assert!(edge_imports(source).is_empty());
}

#[test]
fn should_not_match_a_longer_name_when_a_module_only_starts_like_an_edge() {
    let source =
        "use crate::navigation::X;\nuse crate::history_log::Y;\nuse crate::{terminals::Z};";
    assert!(edge_imports(source).is_empty());
}

#[test]
fn should_ignore_comment_lines_when_they_mention_an_edge() {
    assert!(edge_imports("// see crate::wm::Window\n/// crate::nav").is_empty());
}

#[test]
fn should_allow_the_history_handle_in_ingest_only_when_checking_files_by_name() {
    let source = "use crate::history::{Edge, History};";
    assert!(violations("ingest.rs", source).is_empty());
    assert_eq!(violations("switchboard.rs", source), vec!["history"]);
    assert_eq!(
        violations("ingest.rs", "use crate::wm::Window;"),
        vec!["wm"]
    );
}

#[test]
fn should_flag_an_edge_when_it_is_a_mux_board_or_adapter_module() {
    assert_eq!(edge_imports("use crate::mux::Pane;"), vec!["mux"]);
    assert_eq!(edge_imports("use crate::{board::Palette};"), vec!["board"]);
    assert_eq!(
        edge_imports("crate::adapter::hook_events(h)"),
        vec!["adapter"]
    );
}
