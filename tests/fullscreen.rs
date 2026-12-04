use serde_json::{Value, json};
use switchboard::wm::{Tiled, parse_hyprland_windows};

fn clients(rows: &[(&str, i64, i64, i64)]) -> Value {
    Value::Array(
        rows.iter()
            .map(|(address, x, y, fullscreen)| {
                json!({"address": address, "pid": 1, "mapped": true, "class": "wezterm",
                    "title": "", "workspace": {"id": 2}, "at": [x, y], "fullscreen": fullscreen})
            })
            .collect(),
    )
}

fn positions(tiled: &mut Tiled, rows: &[(&str, i64, i64, i64)]) -> Vec<(String, (i64, i64))> {
    let clients = clients(rows);
    let mut windows = parse_hyprland_windows(&clients);
    tiled.freeze(&clients, &mut windows);
    windows.into_iter().map(|w| (w.address, w.at)).collect()
}

fn at(found: &[(String, (i64, i64))], address: &str) -> (i64, i64) {
    found.iter().find(|(a, _)| a == address).unwrap().1
}

#[test]
fn should_keep_tiled_positions_when_fullscreen_moves_between_windows() {
    let mut tiled = Tiled::default();
    positions(&mut tiled, &[("0xa", 8, 8, 0), ("0xb", 762, 8, 0)]);
    let first = positions(&mut tiled, &[("0xa", 8, 8, 0), ("0xb", 0, 0, 2)]);
    let second = positions(&mut tiled, &[("0xa", 0, 0, 2), ("0xb", 762, 8, 0)]);
    for found in [first, second] {
        assert_eq!(at(&found, "0xa"), (8, 8));
        assert_eq!(at(&found, "0xb"), (762, 8));
    }
}

#[test]
fn should_freeze_position_when_window_is_maximized() {
    let mut tiled = Tiled::default();
    positions(&mut tiled, &[("0xa", 762, 8, 0)]);
    let found = positions(&mut tiled, &[("0xa", 8, 8, 1)]);
    assert_eq!(at(&found, "0xa"), (762, 8));
}

#[test]
fn should_use_reported_position_when_window_was_never_seen_tiled() {
    let mut tiled = Tiled::default();
    let found = positions(&mut tiled, &[("0xa", 0, 0, 2)]);
    assert_eq!(at(&found, "0xa"), (0, 0));
}

#[test]
fn should_follow_new_layout_when_window_leaves_fullscreen() {
    let mut tiled = Tiled::default();
    positions(&mut tiled, &[("0xa", 8, 8, 0)]);
    positions(&mut tiled, &[("0xa", 0, 0, 2)]);
    let found = positions(&mut tiled, &[("0xa", 762, 8, 0)]);
    assert_eq!(at(&found, "0xa"), (762, 8));
    let refrozen = positions(&mut tiled, &[("0xa", 0, 0, 2)]);
    assert_eq!(at(&refrozen, "0xa"), (762, 8));
}

#[test]
fn should_forget_position_when_window_closes() {
    let mut tiled = Tiled::default();
    positions(&mut tiled, &[("0xa", 762, 8, 0), ("0xb", 8, 8, 0)]);
    positions(&mut tiled, &[("0xb", 8, 8, 0)]);
    let found = positions(&mut tiled, &[("0xa", 0, 0, 2), ("0xb", 8, 8, 0)]);
    assert_eq!(at(&found, "0xa"), (0, 0));
}

#[test]
fn should_treat_missing_fullscreen_field_as_tiled() {
    let mut tiled = Tiled::default();
    let clients =
        json!([{"address": "0xa", "pid": 1, "mapped": true, "workspace": {"id": 2}, "at": [5, 6]}]);
    let mut windows = parse_hyprland_windows(&clients);
    tiled.freeze(&clients, &mut windows);
    assert_eq!(windows[0].at, (5, 6));
}
