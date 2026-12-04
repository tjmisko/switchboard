//! The hook binary: forwards one harness hook to the daemon.

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{} {}", env!("CARGO_BIN_NAME"), switchboard::VERSION);
        return;
    }
    std::panic::set_hook(Box::new(|_| {}));
    let _ = std::panic::catch_unwind(switchboard::hook::emit::main);
}
