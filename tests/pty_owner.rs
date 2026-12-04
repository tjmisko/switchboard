#![cfg(target_os = "linux")]
mod common;

use std::{
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};
use switchboard::{
    route::WindowHint,
    route::join,
    terminal::{
        PaneHandle, PtyScan, Terminal, parse_toplevel_tag, parse_tty_index, pts_number,
        pty_owner_panes, scan_pty_owner, tty_number,
    },
    wm::Window,
};

static NEXT: AtomicU32 = AtomicU32::new(0);

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pty_owner")
        .join(name);
    std::fs::read_to_string(path).unwrap()
}

fn window(class: &str, pid: i32, tag: Option<&str>) -> Window {
    Window {
        address: format!("0x{pid:x}"),
        pid,
        class: class.into(),
        title: "scrubbed".into(),
        tag: tag.map(String::from),
        workspace: 2,
        at: (8, 38),
        focused: true,
    }
}

fn scan(ptys: &[u32], tag: Option<&str>) -> PtyScan {
    PtyScan {
        ptys: ptys.to_vec(),
        tag: tag.map(String::from),
    }
}

struct FakeProc(PathBuf);

impl FakeProc {
    fn new() -> FakeProc {
        let dir = common::scratch(format!(
            "switchboard-proc-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        FakeProc(dir)
    }

    fn fd(&self, pid: i32, fd: &str, target: &str, fdinfo: &str) {
        let base = self.0.join(pid.to_string());
        std::fs::create_dir_all(base.join("fd")).unwrap();
        std::fs::create_dir_all(base.join("fdinfo")).unwrap();
        symlink(target, base.join("fd").join(fd)).unwrap();
        std::fs::write(base.join("fdinfo").join(fd), fdinfo).unwrap();
    }

    fn cmdline(&self, pid: i32, bytes: &[u8]) {
        let base = self.0.join(pid.to_string());
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("cmdline"), bytes).unwrap();
    }
}

impl Drop for FakeProc {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn should_parse_the_tty_index_when_given_captured_ptmx_fdinfo() {
    assert_eq!(parse_tty_index(&fixture("fdinfo-ptmx.txt")), Some(1));
}

#[test]
fn should_return_no_index_when_fdinfo_is_malformed() {
    for bad in [
        "",
        "tty-index:",
        "tty-index:\tx",
        "pos:\t0\n",
        "tty-index:\t-1",
    ] {
        assert_eq!(parse_tty_index(bad), None, "{bad:?}");
    }
}

#[test]
fn should_match_the_device_number_when_converting_a_pts_index() {
    if Path::new("/dev/pts/0").exists() {
        assert_eq!(Some(pts_number(0)), tty_number("/dev/pts/0"));
    }
    assert_eq!(pts_number(1), (136 << 8) | 1);
    assert_eq!(pts_number(256), 137 << 8);
}

#[test]
fn should_read_the_toplevel_tag_when_it_is_given_in_either_form() {
    assert_eq!(
        parse_toplevel_tag(b"foot\0--toplevel-tag\0work\0-e\0sh\0"),
        Some("work".into())
    );
    assert_eq!(
        parse_toplevel_tag(b"foot\0--toplevel-tag=work\0"),
        Some("work".into())
    );
}

#[test]
fn should_read_no_tag_when_it_is_missing_or_empty() {
    assert_eq!(parse_toplevel_tag(b"foot\0-e\0sh\0"), None);
    assert_eq!(parse_toplevel_tag(b"foot\0--toplevel-tag\0"), None);
    assert_eq!(parse_toplevel_tag(b"foot\0--toplevel-tag=\0"), None);
    assert_eq!(parse_toplevel_tag(b""), None);
    assert_eq!(parse_toplevel_tag(&[0xff, 0, 0xfe]), None);
}

#[test]
fn should_scan_the_master_when_the_process_has_one_ptmx() {
    let proc = FakeProc::new();
    proc.fd(10, "3", "/dev/ptmx", &fixture("fdinfo-ptmx.txt"));
    proc.fd(10, "4", "/dev/null", "tty-index:\t9\n");
    proc.cmdline(10, b"foot\0--toplevel-tag\0work\0");
    assert_eq!(scan_pty_owner(&proc.0, 10), scan(&[1], Some("work")));
}

#[test]
fn should_scan_nothing_when_the_process_is_gone_or_unreadable() {
    let proc = FakeProc::new();
    assert_eq!(scan_pty_owner(&proc.0, 999), scan(&[], None));
    proc.fd(11, "3", "/dev/ptmx", "garbage");
    assert_eq!(scan_pty_owner(&proc.0, 11), scan(&[], None));
}

#[test]
fn should_list_every_master_once_when_a_process_owns_several() {
    let proc = FakeProc::new();
    proc.fd(12, "3", "/dev/ptmx", "tty-index:\t4\n");
    proc.fd(12, "4", "/dev/ptmx", "tty-index:\t2\n");
    proc.fd(12, "5", "/dev/ptmx", "tty-index:\t2\n");
    assert_eq!(scan_pty_owner(&proc.0, 12).ptys, vec![2, 4]);
}

#[test]
fn should_route_by_pid_when_foot_has_no_tag() {
    let windows = [window("foot", 100, Some(""))];
    let panes = pty_owner_panes(Terminal::Foot, &windows, |_| scan(&[3], None));
    assert_eq!(panes.len(), 1);
    assert_eq!(panes[0].tty, pts_number(3));
    assert_eq!(panes[0].handle, PaneHandle::Window);
    assert_eq!(panes[0].window, WindowHint::Pid(100));
    let routes = join(&panes, &windows);
    assert_eq!(
        routes[&switchboard::model::location::Location::Tty(pts_number(3))]
            .window
            .pid,
        100
    );
    assert!(routes[&switchboard::model::location::Location::Tty(pts_number(3))].focused());
}

#[test]
fn should_route_by_tag_when_foot_window_carries_the_toplevel_tag() {
    let windows = [window("foot", 100, Some("work"))];
    let panes = pty_owner_panes(Terminal::Foot, &windows, |_| scan(&[3], Some("work")));
    assert_eq!(panes[0].window, WindowHint::Tag("work".into()));
    assert_eq!(join(&panes, &windows).len(), 1);
}

#[test]
fn should_fall_back_to_pid_when_the_window_does_not_report_the_tag() {
    let windows = [window("foot", 100, Some(""))];
    let panes = pty_owner_panes(Terminal::Foot, &windows, |_| scan(&[3], Some("work")));
    assert_eq!(panes[0].window, WindowHint::Pid(100));
}

#[test]
fn should_give_no_route_when_two_foot_windows_share_a_tag() {
    let windows = [
        window("foot", 100, Some("work")),
        window("foot", 200, Some("work")),
    ];
    let panes = pty_owner_panes(Terminal::Foot, &windows, |pid| {
        scan(&[pid as u32], Some("work"))
    });
    assert_eq!(panes.len(), 2);
    assert!(join(&panes, &windows).is_empty());
}

#[test]
fn should_use_pid_only_when_the_terminal_is_alacritty() {
    let windows = [window("Alacritty", 300, Some("work"))];
    let panes = pty_owner_panes(Terminal::Alacritty, &windows, |_| scan(&[5], Some("work")));
    assert_eq!(panes.len(), 1);
    assert_eq!(panes[0].window, WindowHint::Pid(300));
    assert_eq!(join(&panes, &windows).len(), 1);
}

#[test]
fn should_give_no_pane_when_one_process_has_several_windows() {
    let windows = [window("foot", 100, None), window("foot", 100, None)];
    let panes = pty_owner_panes(Terminal::Foot, &windows, |_| scan(&[3], None));
    assert!(panes.is_empty());
    let windows = [
        window("Alacritty", 300, None),
        window("Alacritty", 300, None),
    ];
    let panes = pty_owner_panes(Terminal::Alacritty, &windows, |_| scan(&[3], None));
    assert!(panes.is_empty());
}

#[test]
fn should_route_to_the_window_when_one_window_holds_two_ptys() {
    let windows = [window("Alacritty", 100, None)];
    let panes = pty_owner_panes(Terminal::Alacritty, &windows, |_| scan(&[3, 4], None));
    let ttys: Vec<i32> = panes.iter().map(|p| p.tty).collect();
    assert_eq!(ttys, [pts_number(3), pts_number(4)]);
    assert!(
        panes
            .iter()
            .all(|p| p.window == WindowHint::Pid(100) && !p.focused)
    );
    let routes = join(&panes, &windows);
    assert_eq!(routes.len(), 2);
    assert!(routes.values().all(|r| r.window.pid == 100 && !r.focused()));
}

#[test]
fn should_give_no_pane_when_the_process_owns_no_pty() {
    let windows = [window("foot", 100, None)];
    assert!(pty_owner_panes(Terminal::Foot, &windows, |_| scan(&[], None)).is_empty());
}

#[test]
fn should_skip_windows_when_the_class_belongs_to_another_terminal() {
    let windows = [
        window("org.wezfurlong.wezterm", 1, None),
        window("Alacritty", 2, None),
        window("foot", 3, None),
    ];
    let foot = pty_owner_panes(Terminal::Foot, &windows, |pid| scan(&[pid as u32], None));
    assert_eq!(foot.len(), 1);
    assert_eq!(foot[0].window, WindowHint::Pid(3));
    let alacritty = pty_owner_panes(Terminal::Alacritty, &windows, |pid| {
        scan(&[pid as u32], None)
    });
    assert_eq!(alacritty.len(), 1);
    assert_eq!(alacritty[0].window, WindowHint::Pid(2));
}

#[test]
fn should_activate_without_error_when_the_handle_is_the_window() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for terminal in [Terminal::Foot, Terminal::Alacritty] {
        rt.block_on(terminal.activate(&PaneHandle::Window)).unwrap();
        assert!(
            rt.block_on(terminal.is_active(&PaneHandle::Window))
                .unwrap()
        );
    }
}

#[test]
fn should_return_no_panes_when_no_window_manager_windows_exist() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for terminal in [Terminal::Foot, Terminal::Alacritty] {
        assert!(rt.block_on(terminal.panes(&[])).unwrap().is_empty());
    }
}
