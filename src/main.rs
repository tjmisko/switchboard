mod agents;
mod config;
mod live;
mod feed;
mod terminal;
mod nav;

mod harness;
use harness::Harness;

mod utils;

mod process;
use process::{Process, poll_processes};

mod events;
use events::Event;

mod switchboard;
use switchboard::Switchboard;

use std::time::Duration;

mod wm;
use wm::poll_window_manager;

use crate::utils::print_board;

const BOARD_STATE_TICK: u64 = 250;

#[tokio::main]
async fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        match nav::client(&config::runtime_dir().join("commands.sock"), &args.join(" ")).await {
            Ok(response) => { print!("{response}"); if response.starts_with("error:") { std::process::exit(1); } },
            Err(e) => { eprintln!("{e}"); std::process::exit(1); }
        }
        return;
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(256);
    let mut tick = tokio::time::interval(Duration::from_millis(BOARD_STATE_TICK));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::spawn(poll_processes(tx.clone()));
    tokio::spawn(poll_window_manager(tx.clone()));
    let mut board = Switchboard::new();
    let dir = config::runtime_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let (views, view_rx) = tokio::sync::watch::channel(std::sync::Arc::new(live::LiveView::default()));
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = std::fs::File::create(dir.join("daemon.lock")).unwrap();
    lock.try_lock().expect("switchboard is already running");
    let socket = dir.join("commands.sock");
    if socket.exists() { std::fs::remove_file(&socket).unwrap(); }
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    tokio::spawn(nav::serve(listener, view_rx.clone()));
    tokio::spawn(feed::publish(view_rx.clone(), dir.join("live.json")));
    tokio::spawn(async move {
        use std::io::IsTerminal;
        if !std::io::stdout().is_terminal() { return; }
        loop {
            tick.tick().await;
            let view = view_rx.borrow().clone();
            print_board(&view);
        }
    });
    let mut version = 0;
    print!("\x1b[2J\x1b[?25l"); // clear the screen, hide cursor

    // Receive events or render
    loop {
        tokio::select! {
            Some(event) = rx.recv() => {
                let mut at = event.at;
                let mut dirty = board.apply(event);
                for _ in 1..64 {
                    let Ok(event) = rx.try_recv() else { break; };
                    at = at.max(event.at);
                    dirty |= board.apply(event);
                }
                if dirty {
                    version += 1;
                    views.send_replace(std::sync::Arc::new(live::LiveView::new(&board, version, at)));
                }
            },
            _ = tokio::signal::ctrl_c() => { print!("\x1b[?25h"); break; },
        }
    }
}
