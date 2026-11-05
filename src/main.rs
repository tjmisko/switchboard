mod agents;
mod config;
mod live;
mod feed;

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
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(256);
    let mut tick = tokio::time::interval(Duration::from_millis(BOARD_STATE_TICK));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::spawn(poll_processes(tx.clone()));
    tokio::spawn(poll_window_manager(tx.clone()));
    let mut board = Switchboard::new();
    let dir = config::runtime_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let (views, view_rx) = tokio::sync::watch::channel(std::sync::Arc::new(live::LiveView::default()));
    tokio::spawn(feed::publish(view_rx, dir.join("live.json")));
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
            _ = tick.tick() => print_board(&board),
        }
    }
}
