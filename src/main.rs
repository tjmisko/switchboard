mod agents;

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

use crate::{process::ProcessKey, utils::print_board};

const BOARD_STATE_TICK: u64 = 250;

#[tokio::main]
async fn main() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(256);
    let mut tick = tokio::time::interval(Duration::from_millis(BOARD_STATE_TICK));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tokio::spawn(poll_processes(tx.clone()));
    tokio::spawn(poll_window_manager(tx.clone()));
    let mut board = Switchboard::new();
    print!("\x1b[2J\x1b[?25l"); // clear the screen, hide cursor

    // Receive events or render
    loop {
        tokio::select! {
            Some(event) = rx.recv() => board.apply(event),
            _ = tick.tick() => print_board(&board),
        }
    }
}
