mod common;

use std::{path::Path, process::Command};
use switchboard::{
    bar::{Bar, Format},
    present::{self, Feed, Projects},
};

// The first label carries every character a bar format must escape.
const FEED: &str = r#"{"version":1,"targets":[
    {"boot":"01","pid":42,"starttime":100,"project":"a&b<c%{d}e","title":"claude","agent":"claude","cwd":"","status":3,"focused":true},
    {"boot":"01","pid":43,"starttime":200,"project":"proj","title":"Fix the bug","agent":"claude","cwd":"","status":1,"stale":true,"children":1}]}"#;

fn draw(format: Format, slot: Option<usize>) -> String {
    let feed = Feed::from_json(&serde_json::from_str(FEED).unwrap());
    let cells = present::cells(&feed, &Projects::default(), 0);
    Bar { format, slot }.draw(&feed, &cells, true, "chips")
}

const JSON_CELL: &str = r#"{"dim":false,"focused":true,"label":"a&b<c%{d}e","selector":"boot:01:pid:42:start:100","status":"permission","tone":"permission","tooltip":"a&b<c%{d}e\npermission"}"#;

#[test]
fn should_print_the_documented_fields_when_the_format_is_json() {
    let second = r#"{"dim":true,"focused":false,"label":"proj Fix The Bug","selector":"boot:01:pid:43:start:200","status":"working","tone":"working","tooltip":"proj Fix The Bug\nworking"}"#;
    let board = format!(r#"{{"attention":1,"count":2,"mode":"chips","sessions":[{JSON_CELL},{second}],"up":true}}"#);
    assert_eq!(draw(Format::Json, None), board);
    assert_eq!(draw(Format::Json, Some(0)), JSON_CELL);
    assert_eq!(draw(Format::Json, Some(2)), "{}");
}

#[test]
fn should_escape_markup_in_the_tooltip_when_the_format_is_the_waybar_summary() {
    assert_eq!(
        draw(Format::Waybar, None),
        r#"{"class":"attention","text":"2 agents · 1 working · 1 attention","tooltip":"claude · a&amp;b&lt;c%{d}e\nFix the bug · proj","up":true}"#
    );
}

#[test]
fn should_escape_markup_in_a_slot_when_the_format_is_waybar() {
    assert_eq!(
        draw(Format::Waybar, Some(0)),
        r#"{"alt":"permission","class":["permission","focused"],"selector":"boot:01:pid:42:start:100","text":"<span size='90%'><b>a&amp;b&lt;c%{d}e</b></span>","tooltip":"<span variant='small-caps'>a&amp;b&lt;c%{d}e</span>  <span foreground='#9399b2'></span>\n<span foreground='#f38ba8'>● permission · 0m</span>\n\n<span foreground='#9399b2'>up 0m · pid 42 · 0 children</span>"}"#
    );
    assert_eq!(draw(Format::Waybar, Some(9)), r#"{"class":["empty"],"text":""}"#);
}

#[test]
fn should_double_the_percent_sign_when_the_format_is_polybar() {
    let first = r"%{A1:switchboard focus boot\:01\:pid\:42\:start\:100:}%{u#fab387}%{+u}%{F#f38ba8}●%{F-} a&b<c%%{d}e%{-u}%{A}";
    let second = r"%{A1:switchboard focus boot\:01\:pid\:43\:start\:200:}%{F#9399b2}●%{F-} proj Fix The Bug%{A}";
    assert_eq!(draw(Format::Polybar, None), format!("{first}  {second}"));
    assert_eq!(draw(Format::Polybar, Some(1)), second);
    assert_eq!(draw(Format::Polybar, Some(2)), "");
}

#[test]
fn should_print_the_label_as_it_is_when_the_format_is_text() {
    assert_eq!(draw(Format::Text, None), "a&b<c%{d}e (permission)  proj Fix The Bug (working)");
    assert_eq!(draw(Format::Text, Some(0)), "a&b<c%{d}e (permission)");
    assert_eq!(draw(Format::Text, Some(2)), "");
}

fn switchboard(dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_switchboard"));
    command
        .args(args)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("SWITCHBOARD_RUNTIME_DIR", dir.join("run"))
        .env("SWITCHBOARD_STATE_DIR", dir.join("state"))
        .env("SWITCHBOARD_PROJECTS", dir.join("projects.json"))
        .env("SWITCHBOARD_WAYBAR_NO_LAUNCH", "1")
        .env_remove("SWITCHBOARD_WAYBAR_WIDTH")
        .env_remove("SWITCHBOARD_WAYBAR_HIDDEN_FLAG")
        .env_remove("SWITCHBOARD_WAYBAR_COMBINED");
    command
}

fn write_feed(dir: &Path, sessions: usize) {
    let key = switchboard::process::key_for_pid(std::process::id() as i32).unwrap();
    let targets: Vec<_> = (0..sessions)
        .map(|n| {
            serde_json::json!({"boot": "01", "pid": 40 + n, "starttime": 100,
                "project": format!("p<{n}>&"), "title": format!("task {n}"), "agent": "claude",
                "cwd": format!("/nonexistent/p{n}"), "status": 1 + n % 3, "focused": n == 3})
        })
        .collect();
    let view = serde_json::json!({"version": 1, "publisher_pid": key.pid, "publisher_started": key.starttime,
        "publisher_boot": format!("{:032x}", key.boot), "targets": targets});
    std::fs::create_dir_all(dir.join("run")).unwrap();
    switchboard::config::atomic(&dir.join("run/live.json"), view.to_string().as_bytes()).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn should_equal_the_publishers_slot_file_when_the_format_is_waybar_with_slot_3() {
    struct Killed(std::process::Child);
    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let dir = common::scratch_dir(format!("switchboard-bar-slot-{}", std::process::id()));
    write_feed(&dir, 5);
    let _publisher = Killed(switchboard(&dir, &["waybar", "serve"]).spawn().unwrap());
    let file = dir.join("run/slot-3.json");
    common::within(std::time::Duration::from_secs(10), || file.exists());

    let out = switchboard(&dir, &["bar", "--format", "waybar", "--slot", "3"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let published = std::fs::read_to_string(&file).unwrap();
    assert!(published.contains("focused"), "{published}");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), published);
}

#[test]
fn should_refuse_when_the_slot_or_the_format_is_out_of_range() {
    let dir = common::scratch_dir(format!("switchboard-bar-args-{}", std::process::id()));
    write_feed(&dir, 1);
    for args in [
        &["bar", "--slot", "10"][..],
        &["bar", "--slot"],
        &["bar", "--slot", "-1"],
        &["bar", "--format", "html"],
        &["bar", "--format"],
        &["bar", "--follow", "extra"],
    ] {
        let out = switchboard(&dir, args).output().unwrap();
        assert!(!out.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("--slot 0..9"), "{args:?}");
    }
}

#[test]
fn should_print_the_same_line_when_bar_polybar_is_spelled_the_old_way() {
    let dir = common::scratch_dir(format!("switchboard-bar-polybar-{}", std::process::id()));
    write_feed(&dir, 2);
    let old = switchboard(&dir, &["bar", "polybar"]).output().unwrap();
    let new = switchboard(&dir, &["bar", "--format", "polybar"]).output().unwrap();
    assert!(old.status.success(), "{}", String::from_utf8_lossy(&old.stderr));
    assert!(String::from_utf8_lossy(&new.stdout).contains("%{A1:"));
    assert_eq!(old.stdout, new.stdout);
}
