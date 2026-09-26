mod harness;
use harness::Harness;

mod utils;

mod process;
use process::{Process, poll_processes};

mod events;
use events::Event;

use crate::{process::ProcessKey, utils::print_board};

struct Switchboard {
    agents: Vec<Agent>,
}

impl Switchboard {
    fn new() -> Self {
        Self { agents: Vec::new() }
    }

    fn add(&mut self, process: Process) {
        self.agents.push(Agent {
            title: "Placeholder".to_string(),
            project: "Placeholder".to_string(),
            process,
        });
    }

    fn remove(&mut self, p_key: ProcessKey) {
        self.agents.retain(|a| a.process.process_key() != p_key)
    }
}

#[derive(Debug)]
struct Agent {
    title: String,
    project: String,
    process: Process,
}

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
    // How to organize the program?
    // State----board state:
    //
    // Sources:
    // Process monitor
    //   - Detect new processes
    //   -
}
