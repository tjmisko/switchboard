mod common;

use switchboard::config;
use std::{ffi::OsString, path::PathBuf};

fn os(text: &str) -> Option<OsString> {
    Some(text.into())
}

#[test]
fn should_use_xdg_config_home_when_it_is_an_absolute_path() {
    assert_eq!(
        config::config_home_from(os("/x/cfg"), os("/h")),
        PathBuf::from("/x/cfg")
    );
}

#[test]
fn should_fall_back_to_home_config_when_xdg_config_home_is_unset_empty_or_relative() {
    for xdg in [None, os(""), os("rel/cfg")] {
        assert_eq!(
            config::config_home_from(xdg, os("/h")),
            PathBuf::from("/h/.config")
        );
    }
}

#[test]
fn should_end_the_config_dir_with_the_base_name_when_derived() {
    assert!(config::config_dir().ends_with(config::NAME));
}

use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Arc};

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-adopt-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn leftovers(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".adopt"))
        .count()
}

#[test]
fn should_copy_the_legacy_file_when_the_new_file_is_missing() {
    let dir = temp("copy");
    let old = dir.join("old.json");
    let new = dir.join("sub/new.json");
    fs::write(&old, b"{\"a\":1}").unwrap();
    let mtime = fs::metadata(&old).unwrap().modified().unwrap();
    assert!(config::adopt(&new, &old).unwrap());
    assert_eq!(fs::read(&new).unwrap(), b"{\"a\":1}");
    assert_eq!(fs::read(&old).unwrap(), b"{\"a\":1}");
    assert_eq!(fs::metadata(&old).unwrap().modified().unwrap(), mtime);
}

#[test]
fn should_create_the_new_parent_directory_when_it_copies() {
    let dir = temp("parent");
    let old = dir.join("old.json");
    fs::write(&old, b"{}").unwrap();
    config::adopt(&dir.join("a/b/new.json"), &old).unwrap();
    assert!(dir.join("a/b").is_dir());
}

#[test]
fn should_keep_the_new_file_when_both_exist() {
    let dir = temp("both");
    let (old, new) = (dir.join("old.json"), dir.join("new.json"));
    fs::write(&old, b"old").unwrap();
    fs::write(&new, b"new").unwrap();
    assert!(!config::adopt(&new, &old).unwrap());
    assert_eq!(fs::read(&new).unwrap(), b"new");
}

#[test]
fn should_keep_the_new_file_when_it_is_empty_or_invalid_json() {
    let dir = temp("junk");
    let old = dir.join("old.json");
    fs::write(&old, b"{}").unwrap();
    for (i, content) in [&b""[..], b"{not json"].into_iter().enumerate() {
        let new = dir.join(format!("new{i}.json"));
        fs::write(&new, content).unwrap();
        assert!(!config::adopt(&new, &old).unwrap());
        assert_eq!(fs::read(&new).unwrap(), content);
    }
}

#[test]
fn should_do_nothing_when_the_legacy_file_is_missing() {
    let dir = temp("missing");
    let new = dir.join("sub/new.json");
    assert!(!config::adopt(&new, &dir.join("nope.json")).unwrap());
    assert!(!dir.join("sub").exists());
}

#[test]
fn should_do_nothing_when_the_legacy_path_is_a_directory() {
    let dir = temp("isdir");
    fs::create_dir_all(dir.join("old")).unwrap();
    let new = dir.join("sub/new.json");
    assert!(!config::adopt(&new, &dir.join("old")).unwrap());
    assert!(!new.exists());
}

#[test]
fn should_do_nothing_when_old_and_new_are_the_same_path() {
    let dir = temp("same");
    let path = dir.join("p.json");
    fs::write(&path, b"same").unwrap();
    assert!(!config::adopt(&path, &path).unwrap());
    assert_eq!(fs::read(&path).unwrap(), b"same");
}

#[test]
fn should_not_replace_a_dangling_symlink_when_one_sits_at_the_new_path() {
    let dir = temp("dangling");
    let (old, new) = (dir.join("old.json"), dir.join("new.json"));
    fs::write(&old, b"{}").unwrap();
    std::os::unix::fs::symlink(dir.join("gone"), &new).unwrap();
    assert!(!config::adopt(&new, &old).unwrap());
    assert!(fs::symlink_metadata(&new).unwrap().file_type().is_symlink());
}

#[test]
fn should_copy_the_targets_contents_when_the_legacy_file_is_a_symlink() {
    let dir = temp("symlink");
    let (target, old, new) = (dir.join("target.json"), dir.join("old.json"), dir.join("new.json"));
    fs::write(&target, b"target").unwrap();
    std::os::unix::fs::symlink(&target, &old).unwrap();
    assert!(config::adopt(&new, &old).unwrap());
    assert!(fs::symlink_metadata(&new).unwrap().file_type().is_file());
    assert_eq!(fs::read(&new).unwrap(), b"target");
}

#[test]
fn should_leave_no_temp_file_when_it_copies_or_fails() {
    let dir = temp("tmpfile");
    let old = dir.join("old.json");
    fs::write(&old, b"{}").unwrap();
    config::adopt(&dir.join("new.json"), &old).unwrap();
    assert_eq!(leftovers(&dir), 0);

    let locked = dir.join("locked");
    fs::create_dir_all(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let result = config::adopt(&locked.join("new.json"), &old);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    if result.is_ok() {
        return;
    }
    assert_eq!(leftovers(&locked), 0);
    assert_eq!(fs::read(&old).unwrap(), b"{}");
}

#[test]
fn should_copy_exactly_once_when_several_threads_adopt_at_the_same_time() {
    let dir = temp("threads");
    let old = dir.join("old.json");
    fs::write(&old, b"{\"k\":1}").unwrap();
    let new = Arc::new(dir.join("sub/new.json"));
    let old = Arc::new(old);
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (new, old) = (new.clone(), old.clone());
            std::thread::spawn(move || config::adopt(&new, &old).unwrap())
        })
        .collect();
    let copies = handles.into_iter().map(|h| h.join().unwrap()).filter(|c| *c).count();
    assert_eq!(copies, 1);
    assert_eq!(fs::read(&*new).unwrap(), b"{\"k\":1}");
    assert_eq!(leftovers(new.parent().unwrap()), 0);
}
