use switchboard::{
    backfill, collector, config,
    events::{Event, EventKind, Focus},
    federation, feed, ingest,
    live::LiveView,
    nav, process, scan,
    switchboard::Switchboard,
    utils, web, wm,
};
use std::{
    fs::File, io, os::unix::fs::PermissionsExt, path::Path, process::ExitCode, sync::Arc,
    time::Duration,
};
use tokio::{
    net::{TcpListener, UnixDatagram, UnixListener},
    sync::{Notify, mpsc, watch},
    task::{AbortHandle, JoinHandle},
};

const EVENT_QUEUE: usize = 256;
const QUERY_QUEUE: usize = 8;
const CLOCK_TICK: Duration = Duration::from_secs(20);
const RENDER_TICK: Duration = Duration::from_millis(250);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
const HISTORY_RETRY: Duration = Duration::from_secs(1);
const HISTORY_DRAIN: Duration = Duration::from_secs(2);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("{} {}", env!("CARGO_BIN_NAME"), switchboard::VERSION);
        return ExitCode::SUCCESS;
    }
    config::adopt_legacy();
    // The hotkey and menu-bar run loops need the real main thread, so it starts before the runtime.
    let result = match args.as_slice() {
        [keys] if keys == "keys" => switchboard::keys::run(),
        [ui] if ui == "ui" => switchboard::board::run(),
        _ => tokio::runtime::Runtime::new()
            .and_then(|runtime| runtime.block_on(serve(&args))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn serve(args: &[String]) -> io::Result<()> {
    match args.is_empty() {
        true => daemon().await,
        false => switchboard::cli::run(args).await,
    }
}

async fn daemon() -> io::Result<()> {
    let (customs, skipped) = switchboard::harness::load_customs()?;
    for (line, reason) in skipped {
        eprintln!("switchboard: providers line {line} skipped: {reason}");
    }
    let customs: &'static [switchboard::harness::Custom] = Box::leak(customs.into_boxed_slice());
    let _runtime_lock = claim(&config::runtime_dir())?;
    let _state_lock = claim(&config::state_dir())?;
    let hooks = bind_datagram(&config::hooks_socket())?;
    let providers = bind_datagram(&config::providers_socket())?;
    let commands = bind_listener(&config::commands_socket())?;
    let flushed = switchboard::history::Flushed::default();
    let (history, journal, writer) =
        match switchboard::history::start(config::history_path(), HISTORY_RETRY, flushed.clone()) {
            Ok((history, journal, writer)) => (history, Some(journal), Some(writer)),
            Err(error) => {
                eprintln!("switchboard: child history disabled: {error}");
                (std::sync::mpsc::channel().0, None, None)
            }
        };
    let board = recover(journal).await?;
    let _ = history.send(switchboard::history::Record::Import(config::log_dir()));

    let (events, inbox) = mpsc::channel::<Event>(EVENT_QUEUE);
    let now = chrono::Utc::now().timestamp_millis();
    let (views, live) = watch::channel(Arc::new(LiveView::new(&board, 0, now)));
    let (queries, query_inbox) = mpsc::channel(QUERY_QUEUE);
    let rescan = Arc::new(Notify::new());

    let (link, remotes) = switchboard::remote::start(federation::load_hosts()?);
    let mut sources = spawn_sources(hooks, providers, &board, &events, &live, &rescan, customs);
    sources.extend(remotes);
    let mut worker = tokio::spawn(ingest::run(
        board,
        inbox,
        views,
        query_inbox,
        rescan,
        history,
        flushed,
        customs,
    ));
    spawn_readers(commands, &live, queries, &events, link).await?;

    // Receive events or render
    tokio::select! {
        result = &mut worker => {
            return Err(io::Error::other(format!("store stopped: {result:?}")));
        }
        _ = shutdown_signal() => {}
    }
    drain(worker, sources, events, writer).await?;
    utils::restore_terminal();
    Ok(())
}

async fn recover(
    journal: Option<std::sync::mpsc::Receiver<Vec<Event>>>,
) -> io::Result<Switchboard> {
    tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let events = journal.and_then(|j| j.recv().ok()).unwrap_or_default();
        let count = events.len();
        let board = switchboard::journal::replay(events);
        eprintln!(
            "switchboard: replayed {count} journal events in {} ms",
            started.elapsed().as_millis()
        );
        board
    })
    .await
    .map_err(io::Error::other)
}

fn claim(dir: &Path) -> io::Result<File> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let lock = File::create(dir.join("daemon.lock"))?;
    lock.try_lock().map_err(|_| {
        io::Error::other(format!(
            "switchboard is already running: {} is locked",
            dir.display()
        ))
    })?;
    Ok(lock)
}

fn bind_datagram(path: &Path) -> io::Result<UnixDatagram> {
    remove_stale(path)?;
    let socket = UnixDatagram::bind(path)?;
    // Best effort: the kernel may clamp it, and the default still works for hooks.
    let _ = rustix::net::sockopt::set_socket_recv_buffer_size(&socket, switchboard::wire::RECEIVE_BUFFER);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(socket)
}

fn bind_listener(path: &Path) -> io::Result<UnixListener> {
    remove_stale(path)?;
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn remove_stale(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn spawn_sources(
    hooks: UnixDatagram,
    providers: UnixDatagram,
    board: &Switchboard,
    events: &mpsc::Sender<Event>,
    live: &watch::Receiver<Arc<LiveView>>,
    rescan: &Arc<Notify>,
    customs: &'static [switchboard::harness::Custom],
) -> Vec<AbortHandle> {
    let restored = board
        .agents()
        .filter(|a| a.ended_at.is_none() && !a.process.process_key().provided())
        .map(|a| (a.process.process_key(), a.spans.is_suspended()))
        .collect();
    let (backfills, requests) = mpsc::unbounded_channel();
    vec![
        tokio::spawn(collector::run(hooks, events.clone())).abort_handle(),
        tokio::spawn(switchboard::provider::listen(providers, events.clone(), customs)).abort_handle(),
        tokio::spawn(process::poll_processes(
            events.clone(),
            restored,
            live.clone(),
            customs,
        ))
        .abort_handle(),
        tokio::spawn(wm::poll_window_manager(events.clone())).abort_handle(),
        tokio::spawn(scan::run(
            live.clone(),
            events.clone(),
            rescan.clone(),
            backfills,
        ))
        .abort_handle(),
        tokio::spawn(backfill::supervise(requests, backfill::marker_dir())).abort_handle(),
        tokio::spawn(switchboard::codex::run(live.clone(), events.clone())).abort_handle(),
        tokio::spawn(switchboard::codex::recovery::run(live.clone(), events.clone())).abort_handle(),
        tokio::spawn(clock(events.clone())).abort_handle(),
        tokio::spawn(switchboard::announce::run(live.clone())).abort_handle(),
    ]
}

async fn clock(events: mpsc::Sender<Event>) {
    loop {
        tokio::time::sleep(CLOCK_TICK).await;
        if events.send(Event::now(EventKind::Tick)).await.is_err() {
            return;
        }
    }
}

/// Ask for the Accessibility grant that lets navigation raise the exact window, and
/// say which binary to grant when it is missing. macOS shows its dialog once per
/// binary path and build (a marker in the state dir); later starts only check.
fn announce_accessibility() {
    if !wm::Wm::detect().app_granular() {
        return;
    }
    // Under `switchboard-launch` the grant belongs to the launcher, the responsible process.
    let exe = std::env::var_os("SWITCHBOARD_LAUNCHER")
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_exe().ok());
    let stamp = exe.as_ref().map(|exe| {
        let modified = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
        let seconds = modified.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        format!("{} {seconds}", exe.display())
    });
    let marker = config::state_dir().join("ax-prompted");
    let prompt = stamp.as_ref().is_some_and(|stamp| std::fs::read_to_string(&marker).ok().as_ref() != Some(stamp));
    if prompt && let Some(stamp) = &stamp {
        let _ = std::fs::write(&marker, stamp);
    }
    if switchboard::sys::ax_trusted(prompt) {
        eprintln!("switchboard: Accessibility granted, focus raises the exact terminal window");
        return;
    }
    let exe = exe.map_or_else(|| "switchboard".into(), |p| p.display().to_string());
    eprintln!(
        "switchboard: grant Accessibility to {exe} in System Settings > Privacy & Security > Accessibility \
         (Device Control and Data Access on macOS 27); \
         until then focus raises the whole app, not the window"
    );
}

async fn spawn_readers(
    commands: UnixListener,
    live: &watch::Receiver<Arc<LiveView>>,
    queries: mpsc::Sender<ingest::Query>,
    events: &mpsc::Sender<Event>,
    link: switchboard::remote::Link,
) -> io::Result<()> {
    let (focused, focus) = watch::channel(None);
    let (focus_edge, edges) = watch::channel(Focus::None);
    tokio::spawn(record_focus(edges, events.downgrade()));
    announce_accessibility();
    tokio::spawn(nav::serve(
        commands,
        live.clone(),
        focused,
        focus_edge,
        events.downgrade(),
        queries.clone(),
        link.clone(),
    ));
    tokio::spawn(feed::publish_with(
        live.clone(),
        focus,
        config::feed_path(),
        Some(link.view),
    ));
    if let Some(address) = config::listen_address()? {
        let http = TcpListener::bind(address).await?;
        tokio::spawn(web::serve(http, queries, live.clone()));
    }
    tokio::spawn(utils::render(live.clone(), RENDER_TICK));
    Ok(())
}

async fn record_focus(mut edges: watch::Receiver<Focus>, events: mpsc::WeakSender<Event>) {
    loop {
        let target = edges.borrow_and_update().clone();
        let Some(events) = events.upgrade() else {
            return;
        };
        if events
            .send(Event::now(EventKind::Focus(target)))
            .await
            .is_err()
        {
            return;
        }
        drop(events);
        if edges.changed().await.is_err() {
            return;
        }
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

async fn drain(
    worker: JoinHandle<io::Result<()>>,
    sources: Vec<AbortHandle>,
    events: mpsc::Sender<Event>,
    writer: Option<std::thread::JoinHandle<()>>,
) -> io::Result<()> {
    for source in sources {
        source.abort();
    }
    drop(events);
    let result = match tokio::time::timeout(DRAIN_TIMEOUT, worker).await {
        Ok(Ok(Ok(()))) => Ok(()),
        error => Err(io::Error::other(format!(
            "shutdown drain failed: {error:?}"
        ))),
    };
    // The writer gets a bounded wait for its final write, then is left behind.
    let deadline = tokio::time::Instant::now() + HISTORY_DRAIN;
    while writer.as_ref().is_some_and(|w| !w.is_finished())
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    result
}
