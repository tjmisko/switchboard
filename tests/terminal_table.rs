use std::{
    cell::Cell,
    io,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
use switchboard::model::status::Status;
use switchboard::{
    counters::{SPAWNS_OTHER, SPAWNS_WEZTERM},
    feed::terminal_names,
    model::location::Location,
    route::{WindowHint, join},
    sys::{ProcState, Stat},
    terminal::{Found, LastGood, OnFailure, Pane, PaneHandle, Terminal, gather},
    wm::Window,
};

fn window(pid: i32, class: &str) -> Window {
    Window {
        address: format!("0x{pid}"),
        pid,
        class: class.into(),
        title: String::new(),
        tag: None,
        workspace: 1,
        at: (0, 0),
        focused: false,
    }
}

fn pane(terminal: Terminal, tty: i32, window: WindowHint, title: &str) -> Pane {
    Pane {
        tty,
        terminal,
        handle: PaneHandle::Window,
        window,
        focused: true,
        tab: 0,
        col: 0,
        row: 0,
        title: title.into(),
    }
}

fn found(panes: Vec<Pane>) -> io::Result<Found> {
    Ok(Found {
        panes,
        status: Default::default(),
    })
}

fn failed() -> io::Result<Found> {
    Err(io::Error::other("did not answer"))
}

async fn run(
    terminals: &[Terminal],
    windows: &[Window],
    installed: impl Fn(Terminal) -> bool,
    scan: impl Fn(Terminal) -> io::Result<Found>,
) -> io::Result<Found> {
    gather(
        terminals,
        windows,
        installed,
        |t| std::future::ready(scan(t)),
        |_, result| result.ok(),
    )
    .await
}

#[test]
fn should_list_every_terminal_once_when_the_table_is_read() {
    let names: Vec<&str> = Terminal::ALL.iter().map(|t| t.name()).collect();
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), names.len());
    assert!(names.contains(&"wezterm"));
}

#[test]
fn should_report_every_available_terminal_in_capabilities() {
    let every: Vec<String> = Terminal::ALL.iter().map(|t| t.name().to_string()).collect();
    assert_eq!(terminal_names(|_| true), every);
    assert!(terminal_names(|_| false).is_empty());
    assert_eq!(terminal_names(|t| t == Terminal::WezTerm), ["wezterm"]);
}

#[cfg(target_os = "linux")]
#[test]
fn should_report_herdr_in_capabilities_when_it_is_available() {
    assert!(terminal_names(|_| true).contains(&"herdr".to_string()));
    assert!(terminal_names(|_| true).contains(&"tmux".to_string()));
}

#[test]
fn should_fail_the_refresh_when_a_fail_refresh_terminal_fails() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let windows = [window(1, "org.wezfurlong.wezterm")];
    assert_eq!(Terminal::WezTerm.on_failure(), OnFailure::FailRefresh);
    let result = rt.block_on(run(Terminal::ALL, &windows, |_| true, |_| failed()));
    assert!(result.is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn should_fail_the_refresh_when_foot_fails_after_wezterm_answers() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let windows = [window(1, "wezterm"), window(2, "foot")];
    let scan = |t| {
        if t == Terminal::Foot {
            failed()
        } else {
            found(Vec::new())
        }
    };
    assert!(
        rt.block_on(run(Terminal::ALL, &windows, |_| true, scan))
            .is_err()
    );
}

#[test]
fn should_skip_a_skip_terminal_when_it_fails() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let windows = [window(1, "wezterm"), window(2, "kitty")];
    let kept = pane(Terminal::WezTerm, 5, WindowHint::Pid(1), "w");
    let scan = |t| {
        if t == Terminal::Kitty {
            failed()
        } else {
            found(vec![kept.clone()])
        }
    };
    assert_eq!(Terminal::Kitty.on_failure(), OnFailure::Skip);
    let all = rt
        .block_on(run(Terminal::ALL, &windows, |_| false, scan))
        .unwrap();
    assert_eq!(all.panes.len(), 1);
}

#[test]
fn should_keep_the_last_good_panes_when_a_keep_last_good_terminal_fails() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    assert_eq!(Terminal::Tmux.on_failure(), OnFailure::KeepLastGood);
    let answer = Cell::new(true);
    let scan = |_| {
        if answer.get() {
            found(vec![pane(
                Terminal::Tmux,
                7,
                WindowHint::HostTty(1),
                "shell",
            )])
        } else {
            failed()
        }
    };
    let mut held = LastGood::new(Duration::from_secs(10));
    let round = |held: &mut LastGood<Found>| {
        rt.block_on(gather(
            &[Terminal::Tmux],
            &[],
            |_| true,
            |t| std::future::ready(scan(t)),
            |key, result| held.take(key, result, Instant::now()),
        ))
    };
    assert_eq!(round(&mut held).unwrap().panes.len(), 1);
    answer.set(false);
    let again = round(&mut held).unwrap();
    assert_eq!(again.panes.len(), 1);
    assert_eq!(again.panes[0].tty, 7);
}

#[test]
fn should_list_no_panes_when_a_keep_last_good_terminal_fails_with_nothing_held() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let all = rt
        .block_on(run(&[Terminal::Tmux], &[], |_| true, |_| failed()))
        .unwrap();
    assert!(all.panes.is_empty());
}

#[test]
fn should_not_run_a_terminals_program_when_none_of_its_windows_is_listed() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let asked = Cell::new(0);
    let scan = |_| {
        asked.set(asked.get() + 1);
        found(Vec::new())
    };
    let windows = [window(1, "firefox")];
    rt.block_on(run(
        Terminal::ALL
            .iter()
            .filter(|t| !t.window_classes().is_empty())
            .copied()
            .collect::<Vec<_>>()
            .as_slice(),
        &windows,
        |_| true,
        scan,
    ))
    .unwrap();
    assert_eq!(asked.get(), 0);
    rt.block_on(run(
        &[Terminal::WezTerm],
        &[window(1, "org.wezfurlong.wezterm")],
        |_| true,
        scan,
    ))
    .unwrap();
    assert_eq!(asked.get(), 1);
}

#[test]
fn should_build_routes_for_other_terminals_when_wezterm_is_not_installed() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let windows = [window(500, "kitty")];
    let scan = |t| match t {
        Terminal::Kitty => found(vec![pane(Terminal::Kitty, 9, WindowHint::Pid(500), "k")]),
        _ => failed(),
    };
    let all = rt
        .block_on(run(
            Terminal::ALL,
            &windows,
            |t| t != Terminal::WezTerm,
            scan,
        ))
        .unwrap();
    let routes = join(&all.panes, &windows);
    assert_eq!(routes[&Location::Tty(9)].window.address, "0x500");
}

#[cfg(target_os = "linux")]
#[test]
fn should_not_ask_tmux_when_its_binary_is_not_on_the_path() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let asked = Cell::new(0);
    let scan = |_| {
        asked.set(asked.get() + 1);
        found(Vec::new())
    };
    rt.block_on(run(
        &[Terminal::Tmux, Terminal::Herdr],
        &[],
        |_| false,
        scan,
    ))
    .unwrap();
    assert_eq!(asked.get(), 0);
    rt.block_on(run(&[Terminal::Tmux, Terminal::Herdr], &[], |_| true, scan))
        .unwrap();
    assert_eq!(asked.get(), 2);
}

#[cfg(target_os = "linux")]
#[test]
fn should_carry_herdr_status_when_herdr_answers() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let scan = |_| {
        Ok(Found {
            panes: Vec::new(),
            status: [(Location::Tty(3), Status::Working)].into_iter().collect(),
        })
    };
    let all = rt
        .block_on(run(&[Terminal::Herdr], &[], |_| true, scan))
        .unwrap();
    assert_eq!(all.status[&Location::Tty(3)], Status::Working);
}

#[test]
fn should_match_a_window_class_by_the_terminals_own_rule_when_asked() {
    assert!(Terminal::WezTerm.owns_window("org.wezfurlong.wezterm"));
    assert!(!Terminal::WezTerm.owns_window("firefox"));
    assert!(Terminal::Kitty.owns_window("kitty"));
    assert!(!Terminal::Tmux.owns_window("tmux"));
    #[cfg(target_os = "linux")]
    {
        assert!(Terminal::Foot.owns_window("footclient"));
        assert!(Terminal::Foot.owns_window("Foot"));
        assert!(!Terminal::Foot.owns_window("foot-extra"));
        assert!(Terminal::Alacritty.owns_window("Alacritty"));
    }
}

fn stat(comm: &str) -> Stat {
    Stat {
        pid: 1,
        ppid: 0,
        tty: 0,
        starttime: 0,
        state: ProcState::Sleeping,
        comm: comm.into(),
    }
}

#[test]
fn should_not_spawn_a_probe_when_refreshing() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let asked = Cell::new(0);
    let scan = |_| {
        asked.set(asked.get() + 1);
        found(Vec::new())
    };
    let spawns = || SPAWNS_WEZTERM.load(Ordering::Relaxed) + SPAWNS_OTHER.load(Ordering::Relaxed);
    let before = spawns();
    let procs = [stat("tmux: server"), stat("herdr"), stat("zellij")];
    for terminal in Terminal::ALL.iter().copied() {
        rt.block_on(run(&[terminal], &[], |t| t.present(&[]), scan))
            .unwrap();
        assert_eq!(asked.get(), 0, "{}", terminal.name());
        rt.block_on(run(&[terminal], &[], |t| t.present(&procs), scan))
            .unwrap();
        assert_eq!(
            asked.replace(0),
            terminal.window_classes().is_empty() as i32,
            "{}",
            terminal.name()
        );
    }
    assert_eq!(spawns(), before);
}

#[test]
fn should_find_a_backend_by_its_process_name_when_the_table_lists_it() {
    assert!(Terminal::WezTerm.present(&[stat("bash"), stat("wezterm-gui")]));
    assert!(!Terminal::WezTerm.present(&[stat("wezterm")]));
    assert!(!Terminal::WezTerm.present(&[]));
    assert!(Terminal::Tmux.present(&[stat("tmux: server")]));
    assert!(Terminal::Tmux.present(&[stat("tmux")]));
    assert!(!Terminal::Tmux.present(&[stat("tmuxinator")]));
    #[cfg(target_os = "linux")]
    {
        assert!(Terminal::Herdr.present(&[stat("herdr")]));
        assert!(!Terminal::Herdr.present(&[stat("herdr-app"), stat("herdr-core")]));
        assert!(Terminal::Zellij.present(&[stat("zellij")]));
        assert!(!Terminal::Zellij.present(&[stat("zellij-server")]));
    }
}
