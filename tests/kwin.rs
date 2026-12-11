#![cfg(target_os = "linux")]
mod common;

use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use switchboard::wm::{
    Wm, clear_kwin_report, kwin_active, kwin_owner_changed, kwin_script, parse_kwin_report,
    parse_kwin_windows, valid_kwin_address, watch_kwin_checking,
};

const TAG: &str = "sbfixture";
const TERMINAL: &str = "{6f1b0c2a-3d4e-4f50-8a9b-0c1d2e3f4a5b}";
const MISSING: &str = "{00000000-0000-4000-8000-000000000000}";
const FAKE_BUSCTL: &str = r#"#!/bin/sh
dir=$(dirname "$0")
[ "$1" = --user ] && shift
case "$1" in --timeout=*) shift ;; esac
echo "$*" >> "$dir/calls"
case "$1" in
status) [ ! -f "$dir/nokwin" ] ;;
monitor)
  tag=$(printf '%s' "$3" | sed -n "s/.*arg0='\([^']*\)'.*/\1/p")
  while [ ! -f "$dir/pinged" ]; do sleep 0.02; done
  sed -n 1p "$dir/monitor.jsonl" | sed "s/sbfixture/$tag/"
  while [ ! -f "$dir/started" ]; do sleep 0.02; done
  [ -f "$dir/silent" ] && exec sleep 5
  line=2
  grep -q '"focus":"{' "$dir/script.js" && line=3
  grep -q '"focus":"{00000000' "$dir/script.js" && line=4
  sed -n "${line}p" "$dir/monitor.jsonl" | sed "s/sbfixture/$tag/"
  if [ -f "$dir/restart" ]; then rm "$dir/restart"; sed -n 5p "$dir/monitor.jsonl"; fi
  exec sleep 5
  ;;
call)
  case "$5" in
  Report) touch "$dir/pinged"; exit 1 ;;
  loadScript) cp "$7" "$dir/script.js"; echo "i 3" ;;
  start) touch "$dir/started" ;;
  unloadScript) echo "b true" ;;
  isScriptLoaded) if [ -f "$dir/unloaded" ]; then echo "b false"; else echo "b true"; fi ;;
  esac
  ;;
esac
"#;

static NEXT: AtomicU32 = AtomicU32::new(0);

fn fixture_lines() -> Vec<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kwin/monitor.jsonl");
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(String::from)
        .collect()
}

fn report() -> Value {
    parse_kwin_report(&fixture_lines()[1], TAG).unwrap()
}

struct Fake {
    dir: PathBuf,
    run: PathBuf,
    _env: common::env::Env,
}

impl Fake {
    fn new(vars: &[(&str, &str)]) -> Fake {
        let mut env = common::env::lock();
        clear_kwin_report();
        let dir = common::scratch_dir(format!(
            "switchboard-kwin-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let run = dir.join("run");
        let busctl = dir.join("busctl");
        std::fs::write(&busctl, FAKE_BUSCTL).unwrap();
        std::fs::set_permissions(&busctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("monitor.jsonl"), fixture_lines().join("\n") + "\n").unwrap();
        let tools = dir.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        for tool in ["sed", "sleep", "cp", "touch", "grep", "dirname", "rm"] {
            let found = ["/usr/bin", "/bin"]
                .iter()
                .map(|d| Path::new(d).join(tool))
                .find(|p| p.exists())
                .unwrap();
            std::os::unix::fs::symlink(found, tools.join(tool)).unwrap();
        }
        // SAFETY: the env lock serializes every test in this binary.
        unsafe {
            for var in [
                "HYPRLAND_INSTANCE_SIGNATURE",
                "SWAYSOCK",
                "I3SOCK",
                "DISPLAY",
                "XDG_SESSION_TYPE",
            ] {
                env.remove(var);
            }
            env.set("PATH", format!("{}:{}", dir.display(), tools.display()));
            env.set("XDG_RUNTIME_DIR", &dir);
            env.set("SWITCHBOARD_RUNTIME_DIR", &run);
            for (var, value) in vars {
                env.set(var, value);
            }
        }
        Fake {
            dir,
            run,
            _env: env,
        }
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }

    fn watch_loads(&self) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.contains(" loadScript ") && c.contains(" switchboard-watch-"))
            .count()
    }

    async fn until(&self, wait: Duration, done: impl Fn(&Fake) -> bool) -> bool {
        let begun = Instant::now();
        while begun.elapsed() < wait {
            if done(self) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        done(self)
    }

    fn leftover_scripts(&self) -> usize {
        std::fs::read_dir(&self.run).map_or(0, |entries| entries.count())
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn should_parse_windows_when_the_monitor_prints_a_report_fixture() {
    let windows = parse_kwin_windows(&report());
    assert_eq!(windows.len(), 2);
    let terminal = &windows[0];
    assert_eq!(terminal.address, TERMINAL);
    assert_eq!(terminal.pid, 4242);
    assert_eq!(terminal.class, "org.wezfurlong.wezterm");
    assert_eq!(terminal.title, "agent \u{2014} wezterm");
    assert_eq!(terminal.workspace, 2);
    assert_eq!(terminal.at, (0, 36));
    assert!(terminal.focused);
    let konsole = &windows[1];
    assert_eq!(konsole.title, "~ : bash \"quoted\"");
    assert_eq!(konsole.workspace, 0);
    assert_eq!(konsole.at, (960, 541));
    assert!(!konsole.focused);
    assert_eq!(kwin_active(&report()).as_deref(), Some(TERMINAL));
}

#[test]
fn should_ignore_a_line_when_it_is_the_ready_ping_or_for_another_query() {
    let lines = fixture_lines();
    assert_eq!(parse_kwin_report(&lines[0], TAG), None);
    assert_eq!(parse_kwin_report(&lines[1], "sbother"), None);
    let mut renamed: Value = serde_json::from_str(&lines[1]).unwrap();
    renamed["member"] = json!("Other");
    assert_eq!(parse_kwin_report(&renamed.to_string(), TAG), None);
    renamed["member"] = json!("Report");
    renamed["interface"] = json!("org.example.Other");
    assert_eq!(parse_kwin_report(&renamed.to_string(), TAG), None);
    for garbage in [
        "",
        "not json",
        "{}",
        r#"{"interface":"org.switchboard.KWin","member":"Report","payload":{"data":["sbfixture"]}}"#,
        r#"{"interface":"org.switchboard.KWin","member":"Report","payload":{"data":["sbfixture","{"]}}"#,
        r#"{"interface":"org.switchboard.KWin","member":"Report","payload":{"data":["sbfixture","[]"]}}"#,
        r#"{"interface":"org.switchboard.KWin","member":"Report","payload":{"data":["sbfixture",7]}}"#,
    ] {
        assert_eq!(parse_kwin_report(garbage, TAG), None, "{garbage}");
    }
}

#[test]
fn should_return_no_windows_when_the_report_has_wrong_types() {
    let report = json!({"active": 5, "windows": [
        {"id": TERMINAL, "pid": "4242"},
        {"id": TERMINAL, "pid": 99_999_999_999_i64},
        {"id": 7, "pid": 1},
    ]});
    assert!(parse_kwin_windows(&report).is_empty());
    assert_eq!(kwin_active(&report), None);
    assert_eq!(kwin_active(&json!({"active": "not-a-uuid"})), None);
}

#[test]
fn should_reject_an_address_when_it_is_not_a_kwin_uuid() {
    assert!(valid_kwin_address(TERMINAL));
    assert!(valid_kwin_address("{6F1B0C2A-3D4E-4F50-8A9B-0C1D2E3F4A5B}"));
    for bad in [
        "",
        "{}",
        "0x1",
        "6f1b0c2a-3d4e-4f50-8a9b-0c1d2e3f4a5b",
        "{6f1b0c2a-3d4e-4f50-8a9b-0c1d2e3f4a5}",
        "{6f1b0c2a-3d4e-4f50-8a9b-0c1d2e3f4a5bb}",
        "{6f1b0c2a3d4e-4f50-8a9b-0c1d2e3f4a5b-}",
        "{6f1b0c2a-3d4e-4f50-8a9b-0c1d2e3f4a5g}",
        "{6f1b0c2a-3d4e-4f50-8a9b-0c1d2e3f\"5b}",
        "{6f1b0c2a-3d4e-4f50-8a9b-0c1d2e3f4a5b}; x",
    ] {
        assert!(!valid_kwin_address(bad), "{bad}");
    }
}

#[test]
fn should_embed_the_settings_as_json_when_building_a_script() {
    let script = kwin_script("sb\"1\n", Some(TERMINAL), false);
    let first = script.lines().next().unwrap();
    let settings = first
        .strip_prefix("var switchboard = ")
        .and_then(|s| s.strip_suffix(';'))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(settings).unwrap(),
        json!({"tag": "sb\"1\n", "focus": TERMINAL, "watch": false})
    );
    assert!(script.contains("org.switchboard.KWin"));
    let watching = kwin_script(TAG, None, true);
    let settings = watching
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("var switchboard = "))
        .and_then(|s| s.strip_suffix(';'))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(settings).unwrap(),
        json!({"tag": TAG, "focus": null, "watch": true})
    );
}

#[test]
fn should_read_windows_through_a_loaded_script_when_kwin_answers() {
    let fake = Fake::new(&[]);
    let rt = runtime();
    let windows = rt.block_on(Wm::Kwin.windows()).unwrap();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].address, TERMINAL);
    let calls = fake.calls();
    let load = calls
        .iter()
        .position(|c| c.contains(" loadScript "))
        .unwrap();
    let start = calls.iter().position(|c| c.ends_with(" start")).unwrap();
    let unload = calls
        .iter()
        .position(|c| c.contains(" unloadScript "))
        .unwrap();
    assert!(calls[0].starts_with("monitor --json=short --match="));
    assert!(load < start && start < unload, "{calls:?}");
    let plugin = calls[load].rsplit(' ').next().unwrap();
    assert!(calls[unload].ends_with(plugin));
    let script = std::fs::read_to_string(fake.dir.join("script.js")).unwrap();
    assert!(script.contains(r#""focus":null"#));
    assert!(script.contains(r#""watch":false"#));
    assert_eq!(fake.leftover_scripts(), 0);
}

#[test]
fn should_focus_and_unload_the_script_when_kwin_finds_the_window() {
    let fake = Fake::new(&[]);
    let rt = runtime();
    rt.block_on(Wm::Kwin.focus(TERMINAL)).unwrap();
    let script = std::fs::read_to_string(fake.dir.join("script.js")).unwrap();
    assert!(script.contains(&format!(r#""focus":"{TERMINAL}""#)));
    assert!(fake.calls().iter().any(|c| c.contains(" unloadScript ")));
    assert_eq!(fake.leftover_scripts(), 0);
}

#[test]
fn should_fail_the_focus_when_kwin_has_no_such_window() {
    let _fake = Fake::new(&[]);
    let rt = runtime();
    assert!(rt.block_on(Wm::Kwin.focus(MISSING)).is_err());
}

#[test]
fn should_reject_a_malformed_address_before_calling_busctl() {
    let fake = Fake::new(&[]);
    let rt = runtime();
    for bad in ["0xabc", "{x}; rm", ""] {
        assert!(rt.block_on(Wm::Kwin.focus(bad)).is_err(), "{bad}");
    }
    assert!(fake.calls().is_empty());
}

#[test]
fn should_fail_in_time_and_unload_when_kwin_never_reports() {
    let fake = Fake::new(&[]);
    std::fs::write(fake.dir.join("silent"), "").unwrap();
    let rt = runtime();
    let begun = Instant::now();
    assert!(rt.block_on(Wm::Kwin.windows()).is_err());
    assert!(begun.elapsed() < Duration::from_secs(4));
    assert!(fake.calls().iter().any(|c| c.contains(" unloadScript ")));
    assert_eq!(fake.leftover_scripts(), 0);
}

#[test]
fn should_fail_when_busctl_is_missing() {
    let fake = Fake::new(&[]);
    std::fs::remove_file(fake.dir.join("busctl")).unwrap();
    assert!(!Wm::Kwin.available());
    let rt = runtime();
    assert!(rt.block_on(Wm::Kwin.windows()).is_err());
    assert!(rt.block_on(Wm::Kwin.focus(TERMINAL)).is_err());
}

#[test]
fn should_publish_the_active_window_and_cache_windows_when_the_watcher_reports() {
    let fake = Fake::new(&[
        ("WAYLAND_DISPLAY", "wayland-0"),
        ("XDG_CURRENT_DESKTOP", "KDE"),
    ]);
    assert!(Wm::Kwin.available());
    let rt = runtime();
    rt.block_on(async {
        let changed = Arc::new(tokio::sync::Notify::new());
        let (active, mut seen) = tokio::sync::watch::channel(None);
        let (desktop, _found) = tokio::sync::watch::channel(None);
        let task = tokio::spawn(switchboard::wm::watch_layout(
            changed.clone(),
            active,
            desktop,
        ));
        tokio::time::timeout(Duration::from_secs(4), changed.notified())
            .await
            .unwrap();
        let address = seen.borrow_and_update().clone();
        assert_eq!(address.as_deref(), Some(TERMINAL));
        let before = fake.calls().len();
        assert_eq!(Wm::Kwin.windows().await.unwrap().len(), 2);
        assert_eq!(
            Wm::Kwin.active_address().await.unwrap().as_deref(),
            Some(TERMINAL)
        );
        assert_eq!(fake.calls().len(), before);
        task.abort();
    });
    drop(rt);
    let calls = fake.calls();
    let unload = calls
        .iter()
        .position(|c| c.contains("unloadScript s switchboard-watch-"))
        .unwrap();
    let load = calls
        .iter()
        .position(|c| c.contains(" loadScript ") && c.contains(" switchboard-watch-"))
        .unwrap();
    assert!(unload < load, "{calls:?}");
    let plugin = calls[load].rsplit(' ').next().unwrap();
    assert!(
        calls[load..]
            .iter()
            .any(|c| c.ends_with(&format!("unloadScript s {plugin}"))),
        "{calls:?}"
    );
    let script = std::fs::read_to_string(fake.dir.join("script.js")).unwrap();
    assert!(script.contains(r#""watch":true"#));
    assert_eq!(fake.leftover_scripts(), 0);
    clear_kwin_report();
}

#[test]
fn should_see_kwin_leave_the_bus_when_its_name_changes_owner() {
    let lines = fixture_lines();
    assert!(kwin_owner_changed(&lines[4]));
    let mut other: Value = serde_json::from_str(&lines[4]).unwrap();
    other["payload"]["data"][0] = json!("org.kde.plasmashell");
    assert!(!kwin_owner_changed(&other.to_string()));
    for line in &lines[..4] {
        assert!(!kwin_owner_changed(line));
    }
    assert!(!kwin_owner_changed("not json"));
}

#[test]
fn should_not_report_kwin_available_when_kwin_is_not_on_the_bus() {
    let fake = Fake::new(&[]);
    std::fs::write(fake.dir.join("nokwin"), "").unwrap();
    assert!(!Wm::Kwin.available());
    std::fs::remove_file(fake.dir.join("nokwin")).unwrap();
    assert!(Wm::Kwin.available());
    assert!(fake.calls().iter().any(|c| c == "status org.kde.KWin"));
}

#[test]
fn should_reload_the_watcher_when_kwin_restarts() {
    let fake = Fake::new(&[]);
    std::fs::write(fake.dir.join("restart"), "").unwrap();
    let rt = runtime();
    rt.block_on(async {
        let changed = Arc::new(tokio::sync::Notify::new());
        let (active, _seen) = tokio::sync::watch::channel(None);
        let task = tokio::spawn(watch_kwin_checking(
            changed.clone(),
            active,
            Duration::from_secs(30),
        ));
        tokio::time::timeout(Duration::from_secs(4), changed.notified())
            .await
            .unwrap();
        assert!(
            fake.until(Duration::from_secs(6), |f| f.watch_loads() >= 2)
                .await,
            "{:?}",
            fake.calls()
        );
        task.abort();
    });
    drop(rt);
    let calls = fake.calls();
    let first = calls
        .iter()
        .position(|c| c.contains(" loadScript ") && c.contains(" switchboard-watch-"))
        .unwrap();
    let plugin = calls[first].rsplit(' ').next().unwrap();
    let second = first
        + 1
        + calls[first + 1..]
            .iter()
            .position(|c| c.contains(" loadScript ") && c.contains(" switchboard-watch-"))
            .unwrap();
    let unloads = calls[first..second]
        .iter()
        .filter(|c| c.ends_with(&format!("unloadScript s {plugin}")))
        .count();
    assert_eq!(unloads, 2, "{calls:?}");
    clear_kwin_report();
}

#[test]
fn should_reload_the_watcher_when_kwin_no_longer_has_it_loaded() {
    let fake = Fake::new(&[]);
    let rt = runtime();
    rt.block_on(async {
        let changed = Arc::new(tokio::sync::Notify::new());
        let (active, _seen) = tokio::sync::watch::channel(None);
        let task = tokio::spawn(watch_kwin_checking(
            changed.clone(),
            active,
            Duration::from_millis(200),
        ));
        tokio::time::timeout(Duration::from_secs(4), changed.notified())
            .await
            .unwrap();
        let checked = |f: &Fake| {
            f.calls()
                .iter()
                .filter(|c| c.contains(" isScriptLoaded "))
                .count()
                >= 2
        };
        assert!(fake.until(Duration::from_secs(3), checked).await);
        assert_eq!(fake.watch_loads(), 1, "{:?}", fake.calls());
        std::fs::write(fake.dir.join("unloaded"), "").unwrap();
        assert!(
            fake.until(Duration::from_secs(6), |f| f.watch_loads() >= 2)
                .await,
            "{:?}",
            fake.calls()
        );
        task.abort();
    });
    drop(rt);
    clear_kwin_report();
}
