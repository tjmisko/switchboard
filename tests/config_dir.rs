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
