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

mod wm;
use wm::poll_window_manager;

use crate::{process::ProcessKey, utils::print_board};

#[tokio::main]
async fn main() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(256);
    tokio::spawn(poll_processes(tx.clone()));
    tokio::spawn(poll_window_manager(tx.clone()));
    let mut board = Switchboard::new();
    print!("\x1b[2J\x1b[?25l"); // clear the screen, hide cursor

    while let Some(event) = rx.recv().await {
        print_board(&board);
        match event {
            Event::ProcessDetect(p) => board.add(p),
            Event::ProcessDeath(p_key) => board.remove(p_key),
            _ => todo!(),
        }
    }
}
