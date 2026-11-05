use crate::live::LiveView;
use std::fmt::Write as _; // write!/writeln! into a String
use std::io::{IsTerminal, Write}; // write_all/flush on stdout
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

pub async fn render(views: watch::Receiver<Arc<LiveView>>, every: Duration) {
    if !std::io::stdout().is_terminal() {
        return;
    }
    print!("\x1b[2J\x1b[?25l"); // clear the screen, hide cursor
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let view = views.borrow().clone();
        let _ = tokio::task::spawn_blocking(move || print_board(&view)).await;
    }
}

pub fn restore_terminal() {
    if std::io::stdout().is_terminal() {
        print!("\x1b[?25h");
    }
}

pub fn print_board(board: &LiveView) {
    // Build the frame body in memory
    let mut body = String::new();
    for (i, a) in board.targets.iter().enumerate() {
        writeln!(body, "{i}: {a:?}\n").unwrap();
    }

    // Erase to EOL before every newline, including the
    // ones {:#?} inserted, so short lines don't leave tails
    let body = body.replace('\n', "\x1b[K\n");

    // Synchronized update: cursor home, body, erase leftover rows below
    let frame = format!("\x1b[?2026h\x1b[H{body}\x1b[J\x1b[?2026l");
    let mut out = std::io::stdout().lock();
    out.write_all(frame.as_bytes()).unwrap();
    out.flush().unwrap();
}
