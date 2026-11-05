use crate::live::LiveView;
use std::fmt::Write as _; // write!/writeln! into a String
use std::io::Write; // write_all/flush on stdout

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
