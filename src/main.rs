use switchboard::{config, events::Event, feed, live, nav, process::poll_processes, utils::print_board, wm::poll_window_manager};

use std::time::Duration;


const BOARD_STATE_TICK: u64 = 250;

#[tokio::main]
async fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        match nav::client(&config::runtime_dir().join("commands.sock"), &args.join(" ")).await {
            Ok(response) => { print!("{response}"); if response.starts_with("error:") { std::process::exit(1); } },
            Err(e) => { eprintln!("{e}"); std::process::exit(1); }
        }
        return;
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(256);
    let mut tick = tokio::time::interval(Duration::from_millis(BOARD_STATE_TICK));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let dir = config::runtime_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let (views, view_rx) = tokio::sync::watch::channel(std::sync::Arc::new(live::LiveView::default()));
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = std::fs::File::create(dir.join("daemon.lock")).unwrap();
    lock.try_lock().expect("switchboard is already running");
    let socket = dir.join("commands.sock");
    if socket.exists() { std::fs::remove_file(&socket).unwrap(); }
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    let hook_path = dir.join("hooks.sock");
    if hook_path.exists() { std::fs::remove_file(&hook_path).unwrap(); }
    let hooks = tokio::net::UnixDatagram::bind(&hook_path).unwrap();
    std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    tokio::spawn(switchboard::collector::run(hooks, tx.clone()));
    let (log, board) = switchboard::log::Log::recover(&config::state_dir().join("log")).expect("recover event log");
    let restored = board.agents().filter(|a| a.ended_at.is_none()).map(|a| a.process.process_key()).collect();
    tokio::spawn(poll_processes(tx.clone(), restored));
    tokio::spawn(poll_window_manager(tx.clone()));
    let mut worker = tokio::spawn(switchboard::ingest::run(log, board, rx, views));
    tokio::spawn(nav::serve(listener, view_rx.clone()));
    tokio::spawn(feed::publish(view_rx.clone(), dir.join("live.json")));
    tokio::spawn(async move {
        use std::io::IsTerminal;
        if !std::io::stdout().is_terminal() { return; }
        loop {
            tick.tick().await;
            let view = view_rx.borrow().clone();
            print_board(&view);
        }
    });
    print!("\x1b[2J\x1b[?25l"); // clear the screen, hide cursor

    // Receive events or render
    loop {
        tokio::select! {
            result = &mut worker => {
                eprintln!("store stopped: {result:?}");
                std::process::exit(1);
            },
            _ = tokio::signal::ctrl_c() => { print!("\x1b[?25h"); break; },
        }
    }
}
