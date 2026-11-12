// Prints the front-most application pid; `front PID` raises that application first.
#[cfg(target_os = "macos")]
fn main() {
    if let Some(pid) = std::env::args().nth(1).and_then(|a| a.parse().ok())
        && let Err(error) = switchboard::sys::macos::activate_app(pid)
    {
        eprintln!("{error}");
        std::process::exit(1);
    }
    match switchboard::sys::macos::frontmost_pid() {
        Some(pid) => println!("{pid}"),
        None => std::process::exit(2),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("front is macOS only");
    std::process::exit(1);
}
