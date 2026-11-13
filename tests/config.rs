use switchboard::config::resolve_runtime_dir;
use std::ffi::OsString;
use std::path::PathBuf;

fn os(text: &str) -> Option<OsString> {
    Some(text.into())
}

#[test]
fn should_prefer_the_explicit_directory_when_all_sources_are_set() {
    let dir = resolve_runtime_dir(os("/explicit"), os("/xdg"), || Some("/system".into()));
    assert_eq!(dir, Some(PathBuf::from("/explicit")));
}

#[test]
fn should_append_switchboard_to_xdg_when_no_explicit_directory_is_set() {
    let dir = resolve_runtime_dir(None, os("/xdg"), || Some("/system".into()));
    assert_eq!(dir, Some(PathBuf::from("/xdg/switchboard")));
}

#[test]
fn should_append_switchboard_to_the_system_base_when_xdg_is_unset() {
    let dir = resolve_runtime_dir(None, None, || Some("/system".into()));
    assert_eq!(dir, Some(PathBuf::from("/system/switchboard")));
}

#[test]
fn should_find_no_directory_when_every_source_is_absent() {
    assert_eq!(resolve_runtime_dir(None, None, || None), None);
}

#[test]
fn should_not_ask_the_system_when_xdg_is_set() {
    let dir = resolve_runtime_dir(None, os("/xdg"), || panic!("asked the system"));
    assert_eq!(dir, Some(PathBuf::from("/xdg/switchboard")));
}
