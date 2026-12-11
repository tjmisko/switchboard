use std::ffi::OsString;
use std::path::PathBuf;
use switchboard::config::resolve_runtime_dir;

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

#[test]
fn should_default_to_a_new_wezterm_window_when_no_terminal_is_configured() {
    let terminal = switchboard::config::resolve_terminal(None).unwrap();
    assert_eq!(terminal, ["wezterm", "cli", "spawn", "--new-window", "--"]);
    assert_eq!(
        switchboard::config::resolve_terminal(Some("terminal\n")).unwrap(),
        terminal
    );
}

#[test]
fn should_split_the_configured_terminal_when_the_config_names_one() {
    let terminal =
        switchboard::config::resolve_terminal(Some("terminal  foot  -e   # comment\n")).unwrap();
    assert_eq!(terminal, ["foot", "-e"]);
}

#[test]
fn should_refuse_the_config_when_the_terminal_is_set_twice() {
    let error =
        switchboard::config::resolve_terminal(Some("terminal foot\nterminal kitty\n")).unwrap_err();
    assert!(
        error.to_string().contains("terminal is set twice"),
        "{error}"
    );
}

#[test]
fn should_name_the_plan_file_when_the_config_has_a_plan_line() {
    let plan = switchboard::config::resolve_plan;
    assert_eq!(
        plan(Some("plan /home/user/usage.json  # the feed\n")).unwrap(),
        Some(PathBuf::from("/home/user/usage.json"))
    );
    assert_eq!(plan(Some("record nothing\n")).unwrap(), None);
    assert_eq!(plan(Some("plan\n")).unwrap(), None);
    assert_eq!(plan(None).unwrap(), None);
    assert!(
        plan(Some("plan /a\nplan /b\n"))
            .unwrap_err()
            .to_string()
            .contains("plan is set twice")
    );
}

#[test]
fn should_name_the_price_source_when_the_config_has_a_prices_line() {
    let prices = switchboard::config::resolve_prices;
    assert_eq!(
        prices(Some("prices /home/user/prices.json  # mine\n"))
            .unwrap()
            .as_deref(),
        Some("/home/user/prices.json")
    );
    assert_eq!(
        prices(Some("prices off\n")).unwrap().as_deref(),
        Some("off")
    );
    assert_eq!(prices(Some("record nothing\n")).unwrap(), None);
    assert_eq!(prices(Some("prices\n")).unwrap(), None);
    assert_eq!(prices(None).unwrap(), None);
    assert!(
        prices(Some("prices /a\nprices /b\n"))
            .unwrap_err()
            .to_string()
            .contains("prices is set twice")
    );
}

#[test]
fn should_list_the_board_outputs_when_the_config_names_them() {
    let board = switchboard::config::resolve_board;
    let settings = board(Some(
        "board-output DP-1\nboard-output HDMI-A-1  # the side screen\nboard-output DP-1\n",
    ))
    .unwrap();
    assert_eq!(settings.outputs, ["DP-1", "HDMI-A-1"]);
    assert!(board(None).unwrap().outputs.is_empty());
    for bad in ["board-output\n", "board-output DP-1 DP-2\n"] {
        assert!(
            board(Some(bad))
                .unwrap_err()
                .to_string()
                .contains("board-output needs one output name"),
            "{bad}"
        );
    }
}

#[test]
fn should_keep_each_board_color_role_when_the_config_sets_colors() {
    let board = switchboard::config::resolve_board;
    let settings = board(Some(
        "board-color working 225830 3fb950 8cd596\nboard-color text dcdeea\n",
    ))
    .unwrap();
    assert_eq!(
        settings.colors,
        [
            (
                "working".to_owned(),
                vec![
                    "225830".to_owned(),
                    "3fb950".to_owned(),
                    "8cd596".to_owned()
                ]
            ),
            ("text".to_owned(), vec!["dcdeea".to_owned()]),
        ]
    );
    assert!(
        board(Some("board-color text 000000\nboard-color text ffffff\n"))
            .unwrap_err()
            .to_string()
            .contains("board-color text is set twice")
    );
    assert!(board(Some("board-color\n")).is_err());
    // the daemon reads the same file and must accept the lines
    assert!(
        switchboard::config::resolve_terminal(Some("board-output all\nboard-color text 000000\n"))
            .is_ok()
    );
}

#[test]
fn should_read_the_board_scale_when_the_config_sets_a_positive_number() {
    let board = switchboard::config::resolve_board;
    assert_eq!(board(None).unwrap().scale, 1.);
    assert_eq!(board(Some("board-output all\n")).unwrap().scale, 1.);
    for (line, scale) in [
        ("board-scale 1.5\n", 1.5),
        ("board-scale 2  # bigger\n", 2.),
        ("board-scale 1.25\n", 1.25),
        ("board-scale 0.5\n", 0.5),
        ("board-scale 4\n", 4.),
        ("board-scale 1\n", 1.),
    ] {
        assert_eq!(board(Some(line)).unwrap().scale, scale, "{line}");
    }
    // the daemon reads the same file and must accept the line
    assert!(switchboard::config::resolve_terminal(Some("board-scale 1.5\n")).is_ok());
}

#[test]
fn should_reject_the_board_scale_when_it_is_not_a_sensible_number() {
    let board = switchboard::config::resolve_board;
    for bad in [
        "board-scale\n",
        "board-scale 0\n",
        "board-scale -1\n",
        "board-scale -0\n",
        "board-scale NaN\n",
        "board-scale inf\n",
        "board-scale 4.01\n",
        "board-scale 100\n",
        "board-scale big\n",
        "board-scale 1.5x\n",
        "board-scale 1,5\n",
        "board-scale 1.5 2\n",
    ] {
        let error = board(Some(bad)).unwrap_err().to_string();
        assert!(
            error.contains("config line 1: board-scale must be a number"),
            "{bad}: {error}"
        );
    }
    let twice = board(Some("board-scale 1.5\nboard-scale 1.5\n")).unwrap_err();
    assert!(
        twice
            .to_string()
            .contains("config line 2: board-scale is set twice"),
        "{twice}"
    );
}

#[test]
fn should_read_the_board_font_size_when_the_config_sets_one_from_8_to_32() {
    let board = switchboard::config::resolve_board;
    assert_eq!(board(None).unwrap().font_size, 12.);
    for (line, size) in [
        ("board-font-size 15\n", 15.),
        ("board-font-size 8\n", 8.),
        ("board-font-size 32  # big\n", 32.),
        ("board-font-size 13.5\n", 13.5),
    ] {
        assert_eq!(board(Some(line)).unwrap().font_size, size, "{line}");
    }
    let both = board(Some("board-scale 1.25\nboard-font-size 15\n")).unwrap();
    assert_eq!((both.scale, both.font_size), (1.25, 15.));
    // the daemon reads the same file and must accept the line
    assert!(switchboard::config::resolve_terminal(Some("board-font-size 15\n")).is_ok());
}

#[test]
fn should_reject_the_board_font_size_when_it_is_out_of_range_or_not_a_number() {
    let board = switchboard::config::resolve_board;
    for bad in [
        "board-font-size\n",
        "board-font-size 7.9\n",
        "board-font-size 32.5\n",
        "board-font-size 0\n",
        "board-font-size -12\n",
        "board-font-size NaN\n",
        "board-font-size inf\n",
        "board-font-size 12pt\n",
        "board-font-size twelve\n",
        "board-font-size 12 14\n",
    ] {
        let error = board(Some(bad)).unwrap_err().to_string();
        assert!(
            error.contains("config line 1: board-font-size must be a number from 8 to 32 points"),
            "{bad}: {error}"
        );
    }
    let twice = board(Some("board-font-size 14\nboard-font-size 14\n")).unwrap_err();
    assert!(
        twice
            .to_string()
            .contains("config line 2: board-font-size is set twice"),
        "{twice}"
    );
}
