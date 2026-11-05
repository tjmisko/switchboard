use switchboard::{
    config, events::Event, feed, live, nav, process::poll_processes, utils::print_board,
    wm::poll_window_manager,
};

use std::time::Duration;

const BOARD_STATE_TICK: u64 = 250;

#[tokio::main]
async fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args
        .first()
        .is_some_and(|arg| arg == "--help" || arg == "-h")
    {
        println!(
            "switchboard [list | next | prev | attention | focus PID:STARTTIME | mode all|attention | bar | metrics]\nNo arguments starts the daemon. HTTP: 127.0.0.1:8788."
        );
        return;
    }
    if !args.is_empty() {
        if args.as_slice() == ["waybar", "refresh"] {
            if let Err(error) = switchboard::waybar::atomic(
                &config::runtime_dir().join("waybar.refresh"),
                chrono::Utc::now().timestamp_millis().to_string().as_bytes(),
            ) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            return;
        }
        if args.first().is_some_and(|a| a == "display") {
            let result = match args.get(1).map(String::as_str) {
                Some("mode") if args.len() == 3 => switchboard::waybar::set_mode(&args[2]),
                None | Some("status") => switchboard::waybar::mode(),
                _ => Err(std::io::Error::other(
                    "display status | display mode chips|circles|toggle",
                )),
            };
            match result {
                Ok(mode) => println!("{mode}"),
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
            return;
        }
        if args.as_slice() == ["waybar", "serve"] {
            if let Err(error) = switchboard::waybar::run().await {
                eprintln!("Waybar publisher: {error}");
                std::process::exit(1);
            }
            return;
        }
        if args.len() == 3 && args[0] == "waybar" && matches!(args[1].as_str(), "slot" | "focus") {
            let result = args[2]
                .parse::<usize>()
                .map_err(std::io::Error::other)
                .and_then(switchboard::waybar::slot);
            match result {
                Ok(json) if args[1] == "slot" => print!("{json}"),
                Ok(json) => {
                    let row: serde_json::Value = serde_json::from_str(&json).unwrap_or_default();
                    let Some(selector) = row["selector"].as_str() else {
                        eprintln!("slot unavailable");
                        std::process::exit(1);
                    };
                    match nav::client(
                        &config::runtime_dir().join("commands.sock"),
                        &format!("focus {selector}"),
                    )
                    .await
                    {
                        Ok(response) if response == "ok\n" => print!("{response}"),
                        result => {
                            eprintln!("{result:?}");
                            std::process::exit(1);
                        }
                    }
                }
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            }
            return;
        }
        if args.as_slice() == ["bar"] {
            match std::fs::read(config::runtime_dir().join("live.json"))
                .and_then(|bytes| serde_json::from_slice(&bytes).map_err(std::io::Error::other))
            {
                Ok(view) => println!("{}", feed::bar(&view)),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
            return;
        }
        match nav::client(
            &config::runtime_dir().join("commands.sock"),
            &args.join(" "),
        )
        .await
        {
            Ok(response) => {
                print!("{response}");
                if response.starts_with("error:") {
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(256);
    let mut tick = tokio::time::interval(Duration::from_millis(BOARD_STATE_TICK));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let dir = config::runtime_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let (views, view_rx) =
        tokio::sync::watch::channel(std::sync::Arc::new(live::LiveView::default()));
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let lock = std::fs::File::create(dir.join("daemon.lock")).unwrap();
    lock.try_lock().expect("switchboard is already running");
    let socket = dir.join("commands.sock");
    if socket.exists() {
        std::fs::remove_file(&socket).unwrap();
    }
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).unwrap();
    let hook_path = dir.join("hooks.sock");
    if hook_path.exists() {
        std::fs::remove_file(&hook_path).unwrap();
    }
    let hooks = tokio::net::UnixDatagram::bind(&hook_path).unwrap();
    std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let collector = tokio::spawn(switchboard::collector::run(hooks, tx.clone()));
    let state = config::state_dir();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let state_lock = std::fs::File::create(state.join("daemon.lock")).unwrap();
    state_lock
        .try_lock()
        .expect("switchboard state directory is already in use");
    let (log, board) =
        switchboard::log::Log::recover(&config::state_dir().join("log")).expect("recover event log");
    let restored = board
        .agents()
        .filter(|a| a.ended_at.is_none())
        .map(|a| a.process.process_key())
        .collect();
    let discovery = tokio::spawn(poll_processes(tx.clone(), restored, view_rx.clone()));
    let wm = tokio::spawn(poll_window_manager(tx.clone()));
    let tick_tx = tx.clone();
    let clock = tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            if tick_tx
                .send(Event::now(switchboard::events::EventKind::Tick))
                .await
                .is_err()
            {
                return;
            }
        }
    });
    let (queries, query_rx) = tokio::sync::mpsc::channel(8);
    let rescan = std::sync::Arc::new(tokio::sync::Notify::new());
    let scanner = tokio::spawn(switchboard::scan::run(
        view_rx.clone(),
        tx.clone(),
        rescan.clone(),
    ));
    let mut worker = tokio::spawn(switchboard::ingest::run(log, board, rx, views, query_rx, rescan));
    let address = std::env::var("SWITCHBOARD_LISTEN").unwrap_or_else(|_| "127.0.0.1:8788".into());
    if address != "off" {
        let address: std::net::SocketAddr = address
            .parse()
            .expect("SWITCHBOARD_LISTEN must be a socket address or off");
        assert!(address.ip().is_loopback(), "HTTP listens on loopback only");
        let http = tokio::net::TcpListener::bind(address)
            .await
            .expect("bind HTTP listener");
        tokio::spawn(switchboard::web::serve(http, queries, view_rx.clone()));
    }
    let (focused, focus_rx) = tokio::sync::watch::channel(None);
    tokio::spawn(nav::serve(listener, view_rx.clone(), focused, tx.clone()));
    tokio::spawn(feed::publish(
        view_rx.clone(),
        focus_rx,
        dir.join("live.json"),
    ));
    tokio::spawn(async move {
        use std::io::IsTerminal;
        if !std::io::stdout().is_terminal() {
            return;
        }
        loop {
            tick.tick().await;
            let view = view_rx.borrow().clone();
            let _ = tokio::task::spawn_blocking(move || print_board(&view)).await;
        }
    });
    use std::io::IsTerminal;
    if std::io::stdout().is_terminal() {
        print!("\x1b[2J\x1b[?25l"); // clear the screen, hide cursor
    }

    // Receive events or render
    tokio::select! {
            result = &mut worker => {
                eprintln!("store stopped: {result:?}");
                std::process::exit(1);
            },
            _ = shutdown_signal() => {},
    }
    for task in [
        collector.abort_handle(),
        discovery.abort_handle(),
        wm.abort_handle(),
        clock.abort_handle(),
        scanner.abort_handle(),
    ] {
        task.abort();
    }
    drop(tx);
    match tokio::time::timeout(Duration::from_secs(10), worker).await {
        Ok(Ok(Ok(()))) => {}
        error => {
            eprintln!("shutdown drain failed: {error:?}");
            std::process::exit(1);
        }
    }
    if std::io::stdout().is_terminal() {
        print!("\x1b[?25h");
    }
}

async fn shutdown_signal() {
    let mut term =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = term.recv() => {},
    }
}
