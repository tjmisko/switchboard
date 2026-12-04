//! Board rendering in a terminal. (Occasionally useful, primarily for testing purposes.)

use crate::model::live::LiveView;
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

    draw(&body);
}

pub fn watch_body(cells: &[crate::present::Cell]) -> String {
    if cells.is_empty() {
        return "no agents\n".into();
    }
    let mut body = String::new();
    for cell in cells {
        let workspace = cell.workspace.map(|n| n.to_string()).unwrap_or_default();
        let focus = if cell.focused { '*' } else { ' ' };
        writeln!(
            body,
            "{focus} {:<10} {:>3} {} \u{b7} {}",
            if cell.suspended {
                "suspended"
            } else {
                cell.status.name()
            },
            workspace,
            printable(&cell.project),
            printable(&cell.task),
        )
        .unwrap();
    }
    body
}

fn printable(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

pub async fn watch(path: std::path::PathBuf, every: Duration) -> std::io::Result<()> {
    print!("\x1b[2J\x1b[?25l");
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = tokio::signal::ctrl_c() => {
                print!("\x1b[?25h");
                return Ok(());
            }
        }
        let body = match crate::present::read(&path) {
            Ok(feed) => {
                let now = chrono::Utc::now().timestamp_millis();
                watch_body(&crate::present::cells(
                    &feed,
                    &crate::present::Projects::load(),
                    now,
                ))
            }
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => continue,
            Err(_) => "Switchboard is not publishing\n".into(),
        };
        draw(&body);
    }
}

fn draw(body: &str) {
    // Erase to EOL before every newline, including the
    // ones {:#?} inserted, so short lines don't leave tails
    let body = body.replace('\n', "\x1b[K\n");

    // Synchronized update: cursor home, body, erase leftover rows below
    let frame = format!("\x1b[?2026h\x1b[H{body}\x1b[J\x1b[?2026l");
    let mut out = std::io::stdout().lock();
    out.write_all(frame.as_bytes()).unwrap();
    out.flush().unwrap();
}
