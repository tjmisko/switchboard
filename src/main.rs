//! The daemon and CLI entry point.

use std::{
    fs::File, io, os::unix::fs::PermissionsExt, path::Path, process::ExitCode, sync::Arc,
    time::Duration,
};
#[cfg(feature = "dashboard")]
use switchboard::web;
use switchboard::{
    backfill, collector, config, federation, feed,
    history::History,
    model::events::{Event, EventKind, Focus},
    model::ingest,
    model::live::LiveView,
    model::switchboard::Switchboard,
    nav, process, scan, utils, wm,
};
#[cfg(feature = "dashboard")]
use tokio::net::TcpListener;
use tokio::{
    net::{UnixDatagram, UnixListener},
    sync::{Notify, mpsc, watch},
    task::{AbortHandle, JoinHandle},
};

const EVENT_QUEUE: usize = 256;
const QUERY_QUEUE: usize = 8;
#[cfg(feature = "attention")]
const READER_QUEUE: usize = 64;
const CLOCK_TICK: Duration = Duration::from_secs(20);
const RENDER_TICK: Duration = Duration::from_millis(250);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

fn main() -> ExitCode {
    switchboard::counters::START.get_or_init(std::time::Instant::now);
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--version") {
        println!("{} {}", env!("CARGO_BIN_NAME"), switchboard::VERSION);
        return ExitCode::SUCCESS;
    }
    // The hotkey and menu-bar run loops need the real main thread, so it starts before the runtime.
    let result = match args.as_slice() {
        #[cfg(target_os = "macos")]
        [keys] if keys == "keys" => switchboard::keys::run(),
        #[cfg(target_os = "macos")]
        [ui] if ui == "ui" => switchboard::board::run(),
        _ => tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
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
    #[cfg(feature = "attention")]
    let started = chrono::Utc::now().timestamp_millis();
    let (customs, skipped) = switchboard::harness::load_customs()?;
    for (line, reason) in skipped {
        eprintln!("switchboard: harnesses line {line} skipped: {reason}");
    }
    let customs: &'static [switchboard::harness::Custom] = Box::leak(customs.into_boxed_slice());
    let _runtime_lock = claim(&config::runtime_dir())?;
    let _state_lock = claim(&config::state_dir())?;
    let hooks = bind_datagram(&config::hooks_socket())?;
    let reports = bind_datagram(&config::events_socket())?;
    let commands = bind_listener(&config::commands_socket())?;
    let record = config::record()?;
    let (history, board) = recover(record).await?;
    #[cfg(feature = "attention")]
    if record != config::Record::Nothing {
        rebuild_operator(started);
    }

    let (events, inbox) = mpsc::channel::<Event>(EVENT_QUEUE);
    let now = chrono::Utc::now().timestamp_millis();
    let (views, live) = watch::channel(Arc::new(LiveView::new(&board, 0, now)));
    let (queries, query_inbox) = mpsc::channel(QUERY_QUEUE);
    let rescan = Arc::new(Notify::new());

    let (link, remotes) = switchboard::remote::start(federation::load_hosts()?);
    let (samples_tx, samples) = watch::channel(Arc::new(switchboard::nav::PaneSample::empty()));
    #[cfg(feature = "attention")]
    let (reader_reports, reader_inbox) = mpsc::channel(READER_QUEUE);
    #[cfg(feature = "attention")]
    let (reader_view, reader_snapshots) =
        watch::channel(Arc::new(switchboard::readers::Snapshot::default()));
    let mut sources = spawn_sources(hooks, &board, &events, &live, &rescan, customs);
    sources.push(
        tokio::spawn(switchboard::report::listen(
            reports,
            events.clone(),
            customs,
            #[cfg(feature = "attention")]
            reader_reports,
        ))
        .abort_handle(),
    );
    #[cfg(feature = "attention")]
    sources.push(
        tokio::spawn(switchboard::readers::run(
            reader_inbox,
            events.clone(),
            reader_view,
            config::readers()?,
        ))
        .abort_handle(),
    );
    sources.extend(spawn_observers(&live, &samples, &events));
    for (name, path) in config::task_sources()? {
        sources.push(
            tokio::spawn(switchboard::task_source::run(
                name,
                path,
                events.clone(),
                switchboard::task_source::POLL,
            ))
            .abort_handle(),
        );
    }
    #[cfg(all(target_os = "linux", feature = "attention"))]
    switchboard::sys::idle::spawn(events.clone());
    sources.extend(remotes);
    if let Some(command) = config::summarize()? {
        sources.push(tokio::spawn(switchboard::summary::run(live.clone(), command)).abort_handle());
    }
    let mut worker = tokio::spawn(ingest::run_with(
        board,
        inbox,
        views,
        query_inbox,
        rescan,
        history,
        customs,
        still_live,
    ));
    #[cfg(feature = "attention")]
    let reader_feed = Some(reader_snapshots);
    #[cfg(not(feature = "attention"))]
    let reader_feed = ();
    spawn_readers(
        commands,
        &live,
        queries,
        &events,
        link,
        samples_tx,
        record,
        reader_feed,
    )
    .await?;

    // Receive events or render
    tokio::select! {
        result = &mut worker => {
            return Err(io::Error::other(format!("store stopped: {result:?}")));
        }
        _ = shutdown_signal() => {}
    }
    drain(worker, sources, events).await?;
    utils::restore_terminal();
    Ok(())
}

fn still_live(harness: switchboard::Harness, key: process::ProcessKey) -> bool {
    use switchboard::Harness;
    match harness {
        Harness::Codex => switchboard::codex::recovery::live(key),
        Harness::Claude | Harness::Pi | Harness::Opencode | Harness::External(_) => {
            harness.still_live(key)
        }
    }
}

async fn recover(record: config::Record) -> io::Result<(History, Switchboard)> {
    tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let (history, events) = History::open(&record);
        let count = events.len();
        let patterns = config::server_patterns().unwrap_or_default();
        let classifier = switchboard::model::tasks::Classifier {
            server: patterns.server,
            work: patterns.work,
        };
        let board = switchboard::journal::replay_with(events, classifier);
        eprintln!(
            "switchboard: replayed {count} journal events in {} ms",
            started.elapsed().as_millis()
        );
        (history, board)
    })
    .await
    .map_err(io::Error::other)
}

#[cfg(feature = "attention")]
fn rebuild_operator(started: i64) {
    let spawned = std::thread::Builder::new()
        .name("operator-rebuild".into())
        .spawn(move || {
            switchboard::sys::lower_thread_priority();
            let clock = std::time::Instant::now();
            let path = config::history_path();
            match switchboard::history::operator::rebuild_before_start(
                &path,
                started,
                ingest::operator_rules(),
            ) {
                Ok(Some(report)) => eprintln!(
                    "switchboard: rebuilt {} operator rows over {} days in {} ms",
                    report.rows,
                    report.days,
                    clock.elapsed().as_millis()
                ),
                Ok(None) => {}
                Err(error) => eprintln!("switchboard: operator rebuild failed: {error}"),
            }
        });
    if let Err(error) = spawned {
        eprintln!("switchboard: operator rebuild not started: {error}");
    }
}

fn claim(dir: &Path) -> io::Result<File> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    let lock = File::create(dir.join("daemon.lock"))?;
    lock.try_lock().map_err(|_| {
        io::Error::other(format!(
            "Switchboard is already running: {} is locked",
            dir.display()
        ))
    })?;
    Ok(lock)
}

fn bind_datagram(path: &Path) -> io::Result<UnixDatagram> {
    remove_stale(path)?;
    let socket = UnixDatagram::bind(path)?;
    // Best effort: the kernel may clamp it, and the default still works for hooks.
    let _ = rustix::net::sockopt::set_socket_recv_buffer_size(
        &socket,
        switchboard::wire::RECEIVE_BUFFER,
    );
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
    board: &Switchboard,
    events: &mpsc::Sender<Event>,
    live: &watch::Receiver<Arc<LiveView>>,
    rescan: &Arc<Notify>,
    customs: &'static [switchboard::harness::Custom],
) -> Vec<AbortHandle> {
    let restored = board
        .agents()
        .filter(|a| a.ended_at.is_none())
        .filter_map(|a| Some((a.process()?.process_key(), a.spans.is_suspended())))
        .collect();
    let (backfills, requests) = mpsc::unbounded_channel();
    let (hints_tx, hints) = mpsc::channel(16);
    vec![
        tokio::spawn(collector::run(hooks, events.clone(), hints_tx)).abort_handle(),
        tokio::spawn(process::poll_processes(
            events.clone(),
            restored,
            live.clone(),
            customs,
            hints,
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
        tokio::spawn(switchboard::codex::recovery::run(
            live.clone(),
            events.clone(),
        ))
        .abort_handle(),
        tokio::spawn(clock(events.clone())).abort_handle(),
        tokio::spawn(switchboard::announce::run(live.clone())).abort_handle(),
    ]
}

fn spawn_observers(
    live: &watch::Receiver<Arc<LiveView>>,
    samples: &watch::Receiver<Arc<switchboard::nav::PaneSample>>,
    events: &mpsc::Sender<Event>,
) -> Vec<AbortHandle> {
    vec![
        tokio::spawn(switchboard::codex::titles::run(
            live.clone(),
            samples.clone(),
            events.downgrade(),
        ))
        .abort_handle(),
        tokio::spawn(switchboard::claude::idle::run(
            live.clone(),
            samples.clone(),
            events.downgrade(),
        ))
        .abort_handle(),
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

#[allow(clippy::too_many_arguments)]
async fn spawn_readers(
    commands: UnixListener,
    live: &watch::Receiver<Arc<LiveView>>,
    queries: mpsc::Sender<ingest::Query>,
    events: &mpsc::Sender<Event>,
    link: switchboard::remote::Link,
    samples: watch::Sender<Arc<switchboard::nav::PaneSample>>,
    record: config::Record,
    reader_feed: feed::ReadersRx,
) -> io::Result<()> {
    #[cfg(not(feature = "dashboard"))]
    let _ = record;
    let (focused, _) = watch::channel(None);
    let (focus_edge, edges) = watch::channel(Focus::None);
    let focus = focus_edge.subscribe();
    tokio::spawn(record_focus(edges, events.downgrade()));
    let patterns = config::server_patterns().unwrap_or_default();
    let classifier = switchboard::model::tasks::Classifier {
        server: patterns.server,
        work: patterns.work,
    };
    tokio::spawn(nav::serve(
        commands,
        live.clone(),
        nav::Publish {
            focused,
            focus_edge,
            samples,
        },
        events.downgrade(),
        queries.clone(),
        link.clone(),
        Arc::new(classifier),
    ));
    let (lines, subscribers) = watch::channel(Arc::<str>::from(""));
    let socket = switchboard::local::LocalListener::bind(&switchboard::local::socket_for(
        &config::feed_path(),
    ))?;
    tokio::spawn(feed::serve(socket, subscribers));
    tokio::spawn(feed::publish_with(
        live.clone(),
        focus,
        config::feed_path(),
        Some(link.view),
        reader_feed,
        lines,
    ));
    #[cfg(feature = "dashboard")]
    if let config::Record::Dashboard(address) = record {
        let http = TcpListener::bind(address).await?;
        tokio::spawn(web::serve(http, queries));
        let feed = config::plan().unwrap_or_default();
        tokio::spawn(switchboard::plan::poll(config::history_path(), feed));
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
) -> io::Result<()> {
    for source in sources {
        source.abort();
    }
    drop(events);
    match tokio::time::timeout(DRAIN_TIMEOUT, worker).await {
        Ok(Ok(Ok(()))) => Ok(()),
        error => Err(io::Error::other(format!(
            "shutdown drain failed: {error:?}"
        ))),
    }
}
