#![cfg(target_os = "linux")]
mod common;

use serde_json::json;
use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
};
use switchboard::wm::{
    Wm, clear_session_environment,
    gnome::{self, gvariant_string, parse_window_id, parse_windows},
};

// Tests that change the environment run one at a time.
static LOCK: Mutex<()> = Mutex::new(());
const VARS: [&str; 10] = [
    "PATH",
    "XDG_RUNTIME_DIR",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "DBUS_SESSION_BUS_ADDRESS",
];

const FAKE_GDBUS: &str = r#"#!/bin/sh
dir=${0%/*}
for arg; do last=$arg; done
case "$*" in
  *Windows.List*) while IFS= read -r line; do printf '%s\n' "$line"; done < "$dir/list" ;;
  *Windows.GetTitle*) printf '%s\n' "$last" >> "$dir/titled"; printf "('title of %s',)\n" "$last" ;;
  *Windows.Activate*) printf '%s\n' "$last" >> "$dir/activated"; printf '()\n' ;;
  *) exit 1 ;;
esac
"#;

struct Session {
    dir: PathBuf,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl Session {
    fn new(case: &str, vars: &[(&str, &str)]) -> Session {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = common::scratch(format!("switchboard-gnome-{}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let saved = VARS.iter().map(|v| (*v, std::env::var_os(v))).collect();
        // Safe: LOCK serializes every test in this binary.
        unsafe {
            for var in VARS {
                std::env::remove_var(var);
            }
            std::env::set_var("PATH", &dir);
            std::env::set_var("XDG_RUNTIME_DIR", &dir);
            for (var, value) in vars {
                std::env::set_var(var, value);
            }
        }
        clear_session_environment();
        Session {
            dir,
            saved,
            _guard: guard,
        }
    }

    fn wayland(case: &str) -> Session {
        Session::new(
            case,
            &[
                ("WAYLAND_DISPLAY", "wayland-0"),
                ("XDG_CURRENT_DESKTOP", "GNOME"),
            ],
        )
    }

    fn gdbus(&self, script: &str) {
        let path = self.dir.join("gdbus");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn list(&self, reply: &str) {
        std::fs::write(self.dir.join("list"), reply).unwrap();
    }

    fn titled(&self) -> String {
        let text = std::fs::read_to_string(self.dir.join("titled")).unwrap_or_default();
        let mut lines: Vec<&str> = text.lines().collect();
        lines.sort();
        lines.iter().map(|line| format!("{line}\n")).collect()
    }

    fn activated(&self) -> String {
        std::fs::read_to_string(self.dir.join("activated")).unwrap_or_default()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Safe: LOCK is held until this struct finishes dropping.
        unsafe {
            for (var, value) in &self.saved {
                match value {
                    Some(v) => std::env::set_var(var, v),
                    None => std::env::remove_var(var),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn list_reply(windows: &serde_json::Value) -> String {
    let text = windows
        .to_string()
        .replace('\\', "\\\\")
        .replace('\'', "\\'");
    format!("('{text}',)\n")
}

fn two_windows() -> serde_json::Value {
    json!([
        {"id": 11, "pid": 700, "wm_class": "kitty", "wm_class_instance": "kitty",
         "focus": true, "window_type": 0, "in_current_workspace": true},
        {"id": 12, "pid": 800, "wm_class": "", "wm_class_instance": "org.wezfurlong.wezterm",
         "focus": false, "window_type": 0, "title": "shell [sbw:1]", "x": 10, "y": 20},
        {"id": 13, "pid": 900, "wm_class": "gnome-shell", "focus": false, "window_type": 2},
    ])
}

#[test]
fn should_detect_gnome_when_the_wayland_session_names_gnome() {
    let _session = Session::wayland("detect");
    assert_eq!(Wm::detect(), Some(Wm::Gnome));
    assert_eq!(switchboard::wm::unsupported_desktop(), None);
    assert_eq!(Wm::Gnome.name(), "gnome");
}

#[test]
fn should_detect_gnome_when_the_desktop_list_carries_a_vendor_prefix() {
    let _session = Session::new(
        "ubuntu",
        &[
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_CURRENT_DESKTOP", "ubuntu:GNOME"),
        ],
    );
    assert_eq!(Wm::detect(), Some(Wm::Gnome));
}

#[test]
fn should_choose_x11_when_gnome_runs_an_x11_session() {
    let _session = Session::new(
        "x11",
        &[
            ("DISPLAY", ":0"),
            ("XDG_SESSION_TYPE", "x11"),
            ("XDG_CURRENT_DESKTOP", "GNOME"),
        ],
    );
    assert_eq!(Wm::detect(), Some(Wm::X11));
}

#[test]
fn should_not_detect_gnome_when_the_desktop_name_only_contains_gnome() {
    let _session = Session::new(
        "lookalike",
        &[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_CURRENT_DESKTOP", "NotGNOMEish"),
        ],
    );
    assert_eq!(Wm::detect(), None);
}

#[test]
fn should_name_the_extension_as_missing_when_the_shell_does_not_answer() {
    let session = Session::wayland("missing");
    session.gdbus("#!/bin/sh\necho 'No such interface' >&2\nexit 1\n");
    let missing = runtime().block_on(Wm::detect().unwrap().missing());
    assert_eq!(missing, Some(gnome::EXTENSION));
    assert!(gnome::EXTENSION.contains("Window Calls"));
}

#[test]
fn should_name_gdbus_as_missing_when_it_is_not_installed() {
    let _session = Session::wayland("no-gdbus");
    let missing = runtime().block_on(Wm::Gnome.missing());
    assert_eq!(missing, Some(gnome::GDBUS));
}

#[test]
fn should_report_nothing_missing_when_the_extension_answers() {
    let session = Session::wayland("present");
    session.gdbus(FAKE_GDBUS);
    session.list("('[]',)\n");
    assert_eq!(runtime().block_on(Wm::Gnome.missing()), None);
}

#[test]
fn should_report_nothing_missing_for_desktops_that_need_no_extension() {
    let rt = runtime();
    for wm in [Wm::Hyprland, Wm::X11, Wm::I3] {
        assert_eq!(rt.block_on(wm.missing()), None);
    }
}

#[test]
fn should_list_windows_with_titles_when_the_extension_answers() {
    let session = Session::wayland("windows");
    session.gdbus(FAKE_GDBUS);
    session.list(&list_reply(&two_windows()));
    let windows = runtime().block_on(Wm::Gnome.windows()).unwrap();
    let summary: Vec<(&str, i32, &str, &str, bool)> = windows
        .iter()
        .map(|w| {
            (
                w.address.as_str(),
                w.pid,
                w.class.as_str(),
                w.title.as_str(),
                w.focused,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("11", 700, "kitty", "title of 11", true),
            ("12", 800, "org.wezfurlong.wezterm", "shell [sbw:1]", false),
        ]
    );
    assert_eq!(
        runtime().block_on(Wm::Gnome.active_address()).unwrap(),
        Some("11".into())
    );
}

#[test]
fn should_activate_the_window_when_focus_is_asked_for() {
    let session = Session::wayland("focus");
    session.gdbus(FAKE_GDBUS);
    runtime().block_on(Wm::Gnome.focus("12")).unwrap();
    assert_eq!(session.activated(), "12\n");
}

#[test]
fn should_refuse_to_focus_when_the_address_is_not_a_window_id() {
    let session = Session::wayland("bad-focus");
    session.gdbus(FAKE_GDBUS);
    let rt = runtime();
    for address in ["", "0x12", "12; rm", "-1", "99999999999"] {
        assert!(rt.block_on(Wm::Gnome.focus(address)).is_err(), "{address}");
    }
    assert_eq!(session.activated(), "");
}

#[test]
fn should_fail_focus_when_the_extension_is_missing() {
    let session = Session::wayland("focus-missing");
    session.gdbus("#!/bin/sh\nexit 1\n");
    assert!(runtime().block_on(Wm::Gnome.focus("12")).is_err());
}

#[test]
fn should_fail_listing_when_the_reply_is_not_json() {
    let session = Session::wayland("garbage");
    session.gdbus(FAKE_GDBUS);
    session.list("('not json',)\n");
    assert!(runtime().block_on(Wm::Gnome.windows()).is_err());
}

#[test]
fn should_keep_only_normal_windows_with_an_id_and_pid_when_parsing() {
    let list = json!([
        {"id": 1, "pid": 5, "wm_class": "a", "window_type": 0},
        {"id": 2, "pid": 5, "wm_class": "dock", "window_type": 2},
        {"pid": 5, "wm_class": "no id"},
        {"id": 3, "wm_class": "no pid"},
        {"id": 4294967296u64, "pid": 5, "wm_class": "too wide"},
        {"id": 5, "pid": 6},
        "not an object",
    ]);
    let windows = parse_windows(&list);
    let ids: Vec<&str> = windows.iter().map(|w| w.address.as_str()).collect();
    assert_eq!(ids, ["1", "5"]);
    assert_eq!(windows[1].class, "");
    assert_eq!(windows[0].workspace, 0);
    assert!(parse_windows(&json!({"id": 1})).is_empty());
}

#[test]
fn should_read_a_gvariant_string_when_gdbus_prints_one() {
    assert_eq!(gvariant_string("('plain',)\n"), Some("plain".into()));
    assert_eq!(
        gvariant_string(r#"("it's",)"#),
        Some("it's".into()),
        "a single quote switches to double quotes"
    );
    assert_eq!(
        gvariant_string(r"('a\'b\\c\nd\té\U0001F600',)"),
        Some("a'b\\c\nd\té\u{1F600}".into())
    );
    assert_eq!(gvariant_string("('',)"), Some(String::new()));
    assert_eq!(gvariant_string("('ünïcode',)"), Some("ünïcode".into()));
}

#[test]
fn should_refuse_a_gvariant_reply_when_it_is_not_one_string() {
    for reply in [
        "",
        "()",
        "('open",
        "('a', 'b',)",
        "(42,)",
        "('a'b',)",
        r"('\u12',)",
        r"('\uD800',)",
        "'bare'",
    ] {
        assert_eq!(gvariant_string(reply), None, "{reply}");
    }
}

#[test]
fn should_accept_only_decimal_window_ids_that_fit_the_activate_argument() {
    assert_eq!(parse_window_id("12"), Some(12));
    assert_eq!(parse_window_id("4294967295"), Some(u32::MAX));
    for bad in ["", "+1", "-1", "0x1", "4294967296", "1 2"] {
        assert_eq!(parse_window_id(bad), None, "{bad}");
    }
}

fn untitled(ids: std::ops::Range<u32>) -> serde_json::Value {
    ids.map(|id| json!({"id": id, "pid": 700, "wm_class": "kitty", "window_type": 0}))
        .collect()
}

fn failing_gdbus(stderr: &str) -> String {
    format!("#!/bin/sh\necho '{stderr}' >&2\nexit 1\n")
}

#[test]
fn should_list_no_windows_when_the_extension_is_missing() {
    let session = Session::wayland("list-no-extension");
    session.gdbus(&failing_gdbus(
        "Error: GDBus.Error:org.freedesktop.DBus.Error.UnknownMethod: Object does not exist at path",
    ));
    let rt = runtime();
    assert_eq!(rt.block_on(Wm::Gnome.windows()).unwrap(), []);
    assert_eq!(rt.block_on(Wm::Gnome.active_address()).unwrap(), None);
}

#[test]
fn should_list_no_windows_when_gdbus_is_not_installed() {
    let _session = Session::wayland("list-no-gdbus");
    let rt = runtime();
    assert_eq!(rt.block_on(Wm::Gnome.windows()).unwrap(), []);
    assert_eq!(rt.block_on(Wm::Gnome.active_address()).unwrap(), None);
}

#[test]
fn should_list_no_windows_and_name_nothing_missing_when_the_session_bus_is_unreachable() {
    let session = Session::wayland("no-bus");
    session.gdbus(&failing_gdbus(
        "Error connecting: Could not connect: No such file or directory",
    ));
    let rt = runtime();
    assert_eq!(rt.block_on(Wm::Gnome.windows()).unwrap(), []);
    assert_eq!(rt.block_on(Wm::Gnome.missing()), None);
}

#[test]
fn should_fail_listing_and_name_nothing_missing_when_the_shell_errors_otherwise() {
    let session = Session::wayland("timeout");
    session.gdbus(&failing_gdbus("Error: Timeout was reached"));
    let rt = runtime();
    assert!(rt.block_on(Wm::Gnome.windows()).is_err());
    assert_eq!(rt.block_on(Wm::Gnome.missing()), None);
}

#[test]
fn should_name_the_extension_in_the_setup_report_when_the_shell_does_not_answer() {
    let session = Session::wayland("setup-glue");
    session.gdbus(&failing_gdbus(
        "Error: GDBus.Error:org.freedesktop.DBus.Error.UnknownMethod: No such interface",
    ));
    let missing = runtime().block_on(switchboard::setup::desktop_missing());
    assert_eq!(missing.as_deref(), Some(gnome::EXTENSION));
    let facts = switchboard::setup::Facts {
        desktop_missing: missing,
        ..Default::default()
    };
    let report = switchboard::setup::report(&switchboard::setup::evaluate(&facts));
    assert!(
        report.contains(&format!(
            "warn desktop   focus needs {}\n",
            gnome::EXTENSION
        )),
        "{report}"
    );
}

#[test]
fn should_name_nothing_missing_in_setup_when_the_desktop_is_not_gnome() {
    let session = Session::new("setup-x11", &[("DISPLAY", ":0")]);
    session.gdbus(&failing_gdbus("UnknownMethod"));
    assert_eq!(
        runtime().block_on(switchboard::setup::desktop_missing()),
        None
    );
}

#[test]
fn should_reuse_window_titles_when_the_windows_have_not_changed() {
    let session = Session::wayland("title-cache");
    session.gdbus(FAKE_GDBUS);
    session.list(&list_reply(&untitled(501..503)));
    let rt = runtime();
    let first = rt.block_on(Wm::Gnome.windows()).unwrap();
    let second = rt.block_on(Wm::Gnome.windows()).unwrap();
    assert_eq!(first, second);
    assert_eq!(second[1].title, "title of 502");
    assert_eq!(session.titled(), "501\n502\n");
    session.list(&list_reply(&untitled(501..504)));
    rt.block_on(Wm::Gnome.windows()).unwrap();
    assert_eq!(session.titled(), "501\n502\n503\n");
}

#[test]
fn should_keep_each_title_with_its_window_when_many_windows_need_one() {
    let session = Session::wayland("many-titles");
    session.gdbus(FAKE_GDBUS);
    session.list(&list_reply(&untitled(600..640)));
    let windows = runtime().block_on(Wm::Gnome.windows()).unwrap();
    assert_eq!(windows.len(), 40);
    for window in &windows {
        assert_eq!(window.title, format!("title of {}", window.address));
    }
}
