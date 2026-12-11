#![cfg(unix)]
mod common;

use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use switchboard::{
    terminal::{PaneHandle, Terminal},
    wm::Window,
};

// Every test here replaces PATH, so they run one at a time. Nothing else
// lives in this binary, so no other thread spawns processes meanwhile.
static LOCK: Mutex<()> = Mutex::new(());
static NEXT: AtomicU32 = AtomicU32::new(0);

struct Sandbox {
    dir: PathBuf,
    saved_path: Option<std::ffi::OsString>,
    saved_hypr: Option<std::ffi::OsString>,
    saved_runtime: Option<std::ffi::OsString>,
    _guard: MutexGuard<'static, ()>,
}

impl Sandbox {
    fn new() -> Sandbox {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = common::scratch(format!(
            "switchboard-seams-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let saved_path = std::env::var_os("PATH");
        let saved_hypr = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE");
        let saved_runtime = std::env::var_os("XDG_RUNTIME_DIR");
        // Safe: LOCK serializes every test in this binary.
        unsafe {
            std::env::set_var("PATH", &dir);
            std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE");
            std::env::set_var("XDG_RUNTIME_DIR", &dir);
        }
        Sandbox {
            dir,
            saved_path,
            saved_hypr,
            saved_runtime,
            _guard: guard,
        }
    }

    fn log(&self) -> PathBuf {
        self.dir.join("argv.log")
    }

    fn script(&self, name: &str, body: &str, mode: u32) {
        let path = self.dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\nPATH=/usr/bin:/bin\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn fake(&self, name: &str, stdout: &str) {
        self.script(
            name,
            &format!(
                "echo \"{name} $*\" >> {}\ncat <<'EOF'\n{stdout}\nEOF",
                self.log().display()
            ),
            0o755,
        );
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // Safe: LOCK is still held until this struct finishes dropping.
        unsafe {
            match &self.saved_path {
                Some(v) => std::env::set_var("PATH", v),
                None => std::env::remove_var("PATH"),
            }
            match &self.saved_hypr {
                Some(v) => std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", v),
                None => std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE"),
            }
            match &self.saved_runtime {
                Some(v) => std::env::set_var("XDG_RUNTIME_DIR", v),
                None => std::env::remove_var("XDG_RUNTIME_DIR"),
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

fn handle() -> PaneHandle {
    PaneHandle::WezTerm {
        socket: None,
        gui: Some(1),
        window: 2,
        pane: 3,
    }
}

fn wezterm_window() -> Window {
    Window {
        address: "0x1".into(),
        pid: 42,
        class: "org.wezfurlong.wezterm".into(),
        title: "t".into(),
        tag: None,
        workspace: 1,
        at: (0, 0),
        focused: true,
    }
}

#[test]
fn should_build_the_expected_commands_when_activating_and_focusing_with_fakes() {
    let sb = Sandbox::new();
    sb.fake("wezterm", "[]");
    let rt = runtime();
    rt.block_on(Terminal::WezTerm.activate(&handle())).unwrap();
    assert!(!rt.block_on(Terminal::WezTerm.is_active(&handle())).unwrap());
    let log = std::fs::read_to_string(sb.log()).unwrap();
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(
        lines[0],
        "wezterm cli --no-auto-start activate-pane --pane-id 3"
    );
    assert!(Terminal::WezTerm.available());
}

#[test]
fn should_report_unavailable_when_the_binary_is_missing() {
    let _sb = Sandbox::new();
    assert!(!Terminal::WezTerm.available());
    #[cfg(target_os = "linux")]
    assert!(!switchboard::wm::Wm::Hyprland.available());
}

#[test]
fn should_report_unavailable_when_the_binary_is_not_executable() {
    let sb = Sandbox::new();
    sb.script("wezterm", "exit 0", 0o644);
    assert!(!Terminal::WezTerm.available());
}

#[test]
fn should_return_an_error_when_a_command_exceeds_the_timeout() {
    let sb = Sandbox::new();
    sb.script("wezterm", "exec sleep 5", 0o755);
    let rt = runtime();
    let start = Instant::now();
    assert!(rt.block_on(Terminal::WezTerm.activate(&handle())).is_err());
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[test]
fn should_return_an_error_when_a_command_exits_nonzero() {
    let sb = Sandbox::new();
    sb.script("wezterm", "exit 1", 0o755);
    let rt = runtime();
    assert!(rt.block_on(Terminal::WezTerm.activate(&handle())).is_err());
}

#[test]
fn should_return_an_error_when_wezterm_output_is_not_json() {
    let sb = Sandbox::new();
    sb.fake("wezterm", "\\xff garbage ][");
    let rt = runtime();
    assert!(rt.block_on(Terminal::WezTerm.panes(&[])).is_err());
    assert!(
        rt.block_on(Terminal::WezTerm.panes(&[wezterm_window()]))
            .is_err()
    );
}

#[test]
fn should_return_no_panes_without_error_when_the_tty_name_does_not_resolve() {
    let sb = Sandbox::new();
    sb.fake(
        "wezterm",
        r#"[{"tty_name":"/nonexistent/pty","pane_id":1,"window_id":0}]"#,
    );
    let rt = runtime();
    let panes = rt.block_on(Terminal::WezTerm.panes(&[])).unwrap();
    assert!(panes.is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn should_report_unavailable_when_the_foot_or_alacritty_binary_is_missing() {
    let sb = Sandbox::new();
    assert!(!Terminal::Foot.available());
    assert!(!Terminal::Alacritty.available());
    sb.fake("foot", "");
    sb.fake("alacritty", "");
    assert!(Terminal::Foot.available());
    assert!(Terminal::Alacritty.available());
}

#[cfg(target_os = "linux")]
fn tmux_handle() -> PaneHandle {
    PaneHandle::Tmux {
        socket: "/tmp/scrubbed/t.sock".into(),
        pane: "%3".into(),
        client: "/dev/pts/9".into(),
    }
}

#[cfg(target_os = "linux")]
fn tmux_fixture(name: &str) -> String {
    std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/tmux")
            .join(name),
    )
    .unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn should_build_one_chained_command_when_activating_a_tmux_pane_with_a_fake() {
    let sb = Sandbox::new();
    sb.fake("tmux", "");
    let rt = runtime();
    rt.block_on(Terminal::Tmux.activate(&tmux_handle()))
        .unwrap();
    let log = std::fs::read_to_string(sb.log()).unwrap();
    assert_eq!(
        log.trim(),
        "tmux -S /tmp/scrubbed/t.sock select-window -t %3 ; select-pane -t %3 ; switch-client -c /dev/pts/9 -t %3"
    );
    assert!(Terminal::Tmux.available());
}

#[cfg(target_os = "linux")]
#[test]
fn should_report_active_only_when_tmux_answers_all_three_true() {
    let sb = Sandbox::new();
    let rt = runtime();
    sb.fake("tmux", "111");
    assert!(
        rt.block_on(Terminal::Tmux.is_active(&tmux_handle()))
            .unwrap()
    );
    let log = std::fs::read_to_string(sb.log()).unwrap();
    assert!(log.contains("display-message -p -c /dev/pts/9 -t %3 #{pane_active}"));
    for answer in ["110", "011", "101", "", "garbage"] {
        sb.fake("tmux", answer);
        assert!(
            !rt.block_on(Terminal::Tmux.is_active(&tmux_handle()))
                .unwrap()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn should_report_unavailable_when_the_tmux_binary_is_missing() {
    let _sb = Sandbox::new();
    assert!(!Terminal::Tmux.available());
}

#[cfg(target_os = "linux")]
#[test]
fn should_refuse_to_activate_when_the_handle_belongs_to_another_terminal() {
    let sb = Sandbox::new();
    sb.fake("tmux", "");
    sb.fake("wezterm", "[]");
    let rt = runtime();
    assert!(rt.block_on(Terminal::Tmux.activate(&handle())).is_err());
    assert!(
        rt.block_on(Terminal::WezTerm.activate(&tmux_handle()))
            .is_err()
    );
    assert!(rt.block_on(Terminal::Tmux.is_active(&handle())).is_err());
    assert!(!sb.log().exists());
}

#[cfg(target_os = "linux")]
#[test]
fn should_list_panes_from_both_tmux_queries_when_a_fake_replays_fixtures() {
    let sb = Sandbox::new();
    sb.script(
        "tmux",
        &format!(
            "echo \"tmux $*\" >> {}\ncase \"$*\" in\n*list-clients*) cat {} ;;\n*) cat {} ;;\nesac",
            sb.log().display(),
            sb.dir.join("clients.tsv").display(),
            sb.dir.join("panes.tsv").display(),
        ),
        0o755,
    );
    std::fs::write(sb.dir.join("clients.tsv"), tmux_fixture("list-clients.tsv")).unwrap();
    std::fs::write(sb.dir.join("panes.tsv"), tmux_fixture("list-panes.tsv")).unwrap();
    let rt = runtime();
    let panes = rt
        .block_on(switchboard::terminal::tmux_panes_for(std::path::Path::new(
            "/tmp/s.sock",
        )))
        .unwrap();
    assert_eq!(panes.len(), 3);
    let log = std::fs::read_to_string(sb.log()).unwrap();
    assert!(log.contains("tmux -S /tmp/s.sock list-panes -a -F "));
    assert!(log.contains("tmux -S /tmp/s.sock list-clients -F "));
}

#[cfg(target_os = "linux")]
#[test]
fn should_return_an_error_when_tmux_output_is_malformed_or_the_command_fails() {
    let sb = Sandbox::new();
    let rt = runtime();
    let socket = std::path::Path::new("/tmp/s.sock");
    sb.fake("tmux", "this is not a pane list");
    assert!(
        rt.block_on(switchboard::terminal::tmux_panes_for(socket))
            .is_err()
    );
    sb.script("tmux", "exit 1", 0o755);
    assert!(
        rt.block_on(switchboard::terminal::tmux_panes_for(socket))
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn should_return_an_error_when_a_tmux_command_exceeds_the_timeout() {
    let sb = Sandbox::new();
    sb.script("tmux", "exec sleep 5", 0o755);
    let rt = runtime();
    let start = Instant::now();
    assert!(
        rt.block_on(Terminal::Tmux.activate(&tmux_handle()))
            .is_err()
    );
    assert!(
        rt.block_on(switchboard::terminal::tmux_panes_for(std::path::Path::new(
            "/tmp/s.sock"
        )))
        .is_err()
    );
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[cfg(target_os = "linux")]
fn zellij_handle() -> PaneHandle {
    PaneHandle::Zellij {
        session: "work".into(),
        pane: 4,
    }
}

#[cfg(target_os = "linux")]
#[test]
fn should_focus_the_pane_by_id_in_its_session_when_activating_a_zellij_pane_with_a_fake() {
    let sb = Sandbox::new();
    sb.fake("zellij", "");
    let rt = runtime();
    rt.block_on(Terminal::Zellij.activate(&zellij_handle()))
        .unwrap();
    let log = std::fs::read_to_string(sb.log()).unwrap();
    assert_eq!(
        log.trim(),
        "zellij --session work action focus-pane-id terminal_4"
    );
    assert!(Terminal::Zellij.available());
}

#[cfg(target_os = "linux")]
#[test]
fn should_report_active_only_when_a_zellij_client_has_the_pane_focused() {
    let sb = Sandbox::new();
    let rt = runtime();
    sb.fake(
        "zellij",
        "CLIENT_ID  ZELLIJ_PANE_ID RUNNING_COMMAND\n1          terminal_4     N/A",
    );
    assert!(
        rt.block_on(Terminal::Zellij.is_active(&zellij_handle()))
            .unwrap()
    );
    let log = std::fs::read_to_string(sb.log()).unwrap();
    assert_eq!(log.trim(), "zellij --session work action list-clients");
    for answer in [
        "CLIENT_ID ZELLIJ_PANE_ID RUNNING_COMMAND\n1 terminal_14 N/A",
        "CLIENT_ID ZELLIJ_PANE_ID RUNNING_COMMAND\n1 plugin_4 N/A",
        "",
    ] {
        sb.fake("zellij", answer);
        assert!(
            !rt.block_on(Terminal::Zellij.is_active(&zellij_handle()))
                .unwrap()
        );
    }
    sb.script("zellij", "exit 1", 0o755);
    assert!(
        rt.block_on(Terminal::Zellij.is_active(&zellij_handle()))
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[test]
fn should_refuse_a_zellij_handle_when_activating_another_terminal() {
    let sb = Sandbox::new();
    sb.fake("zellij", "");
    sb.fake("tmux", "");
    let rt = runtime();
    assert!(
        rt.block_on(Terminal::Tmux.activate(&zellij_handle()))
            .is_err()
    );
    assert!(
        rt.block_on(Terminal::Zellij.activate(&tmux_handle()))
            .is_err()
    );
    assert!(!sb.log().exists());
}

#[cfg(target_os = "linux")]
#[test]
fn should_report_unavailable_when_the_zellij_binary_is_missing() {
    let _sb = Sandbox::new();
    assert!(!Terminal::Zellij.available());
}
