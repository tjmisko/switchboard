mod harness;
use harness::Harness;

mod utils;

mod process;
use process::{Process, poll_processes};

mod events;
use events::Event;

#[tokio::main]
async fn main() {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Event>(256);
    tokio::spawn(poll_processes(tx.clone()));
    let mut board: Vec<Process> = vec![];
    print!("\x1b[2J\x1b[?25l"); // clear the screen, hide cursor

    while let Some(event) = rx.recv().await {
        println!("{:?}", event);
    }
    // How to organize the program?
    // State----board state:
    //
    // Sources:
    // Process monitor
    //   - Detect new processes
    //   -
}
