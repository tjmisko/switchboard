// Prints the front-most application pid; `front PID` raises that application first.
fn main() {
    if let Some(pid) = std::env::args().nth(1).and_then(|a| a.parse().ok()) {
        if let Err(error) = switchboard::sys::activate_app(pid) {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
    match switchboard::sys::frontmost_pid() {
        Some(pid) => println!("{pid}"),
        None => std::process::exit(2),
    }
}
