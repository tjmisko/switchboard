//! Navigation: joins sessions to routes, handles current focus state, and serves the navigation command socket.

use crate::{
    federation::{self, RemoteKey, RemoteRow, RowId},
    model::agents::AgentKey,
    model::live::{LiveView, Target},
    model::location::Location,
    model::status::{Status, Tone},
    remote::{Link, Msg},
    route::{Route, join},
    terminal::{PaneHandle, Terminal},
    wm::{Desktop, Wm},
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
pub mod commands;
pub mod focus;
mod sample;
mod state;

pub use sample::{PaneSample, PaneTitle};
pub use state::{Done, Nav};

use focus::FocusStrategy;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{mpsc, oneshot, watch},
};

/// Mux windows a WezTerm GUI shows, as far as the routes know.
pub fn gui_windows(routes: &HashMap<Location, Route>, gui: i64) -> usize {
    routes
        .values()
        .filter_map(|r| match r.wezterm_ids()? {
            (Some(g), window, _) if g == gui => Some(window),
            _ => None,
        })
        .collect::<std::collections::HashSet<u64>>()
        .len()
}

/// Whether an app-level route's GUI shows more than one mux window.
pub fn multi_window(app_level: bool, routes: &HashMap<Location, Route>, route: &Route) -> bool {
    if !app_level || route.window.address.starts_with("ax:") {
        return false;
    }
    let Some((Some(gui), _, _)) = route.wezterm_ids() else {
        return false;
    };
    gui_windows(routes, gui) > 1
}

/// The tty that carries the window-raise request: the route's WezTerm pane, when needed.
pub fn raise_tty(route: &Route, raise: bool) -> Option<i32> {
    if !raise {
        return None;
    }
    route
        .chain
        .iter()
        .find(|p| matches!(p.handle, PaneHandle::WezTerm { .. }))
        .map(|p| p.tty)
}

pub fn route_for_address(
    routes: &HashMap<Location, Route>,
    address: Option<&str>,
    current: Option<Location>,
) -> Option<Location> {
    let address = address?;
    let on = |address: &str| -> Vec<Location> {
        routes
            .iter()
            .filter(|(_, route)| route.window.address == address)
            .map(|(tty, _)| *tty)
            .collect()
    };
    let mut ttys = on(address);
    // A window Accessibility names but no pane claims may still be a window of an app-level route
    if ttys.is_empty()
        && let Some((pid, _)) = crate::wm::parse_ax_address(address)
    {
        ttys = on(&crate::wm::app_address(pid));
    }
    ttys.sort_unstable();
    if ttys.len() <= 1 {
        return ttys.first().copied();
    }
    let mut focused = ttys
        .iter()
        .filter(|tty| routes[tty].chain.iter().all(|p| p.focused));
    if let (Some(tty), None) = (focused.next(), focused.next()) {
        return Some(*tty);
    }
    current
        .filter(|tty| ttys.contains(tty))
        .or(ttys.first().copied())
}

#[derive(Clone)]
pub struct Map {
    pub sampled: Instant,
    pub routes: HashMap<Location, Route>,
    pub focused: Option<Location>,
    pub herdr: HashMap<Location, Status>,
}

pub fn publish_refresh<T>(
    tx: &watch::Sender<Arc<T>>,
    refreshed: io::Result<T>,
    failure: &mut Option<String>,
) -> Option<Arc<T>> {
    match refreshed {
        Ok(value) => {
            *failure = None;
            let value = Arc::new(value);
            tx.send_replace(value.clone());
            Some(value)
        }
        Err(e) => {
            let text = e.to_string();
            if failure.as_deref() != Some(text.as_str()) {
                eprintln!("route refresh failed, keeping previous map: {e}");
                *failure = Some(text);
            }
            None
        }
    }
}

pub fn route_for_command(
    routes: &HashMap<Location, Route>,
    tty: Location,
    sampled: Instant,
    now: Instant,
) -> Option<(&Route, bool)> {
    let route = routes.get(&tty)?;
    Some((
        route,
        now.saturating_duration_since(sampled) > Duration::from_secs(5),
    ))
}

async fn refresh(wm: Option<impl Desktop>) -> io::Result<Map> {
    let sampled = Instant::now();
    let windows = match wm {
        Some(wm) => wm.windows().await?,
        None => Vec::new(),
    };
    let procs = crate::sys::recent(crate::sys::RECENT);
    let found = crate::terminal::gather(
        Terminal::ALL,
        &windows,
        |terminal| terminal.present(&procs),
        |terminal| terminal.scan(&windows),
        crate::terminal::last_good_found,
    )
    .await?;
    let (panes, herdr) = (found.panes, found.status);
    tokio::task::spawn_blocking(move || {
        let routes = join(&panes, &windows);
        let mut focused = routes.iter().filter(|(_, route)| route.focused());
        let focused = match (focused.next(), focused.next()) {
            (Some((tty, _)), None) => Some(*tty),
            _ => None,
        };
        Map {
            sampled,
            routes,
            focused,
            herdr,
        }
    })
    .await
    .map_err(io::Error::other)
}

#[derive(Debug, PartialEq)]
pub struct PaneState {
    pub gui: i64,
    pub window: u64,
    pub pane: u64,
    pub focused: bool,
    pub seen_ms: Option<u64>,
}

#[derive(Default)]
pub struct PaneFocus {
    last: std::collections::HashMap<(i64, u64), u64>,
}

impl PaneFocus {
    pub fn switched(&mut self, state: &PaneState) -> bool {
        if !state.focused {
            return false;
        }
        let previous = self.last.insert((state.gui, state.window), state.pane);
        previous.is_some_and(|pane| pane != state.pane)
    }
}

pub fn parse_pane_state(command: &str) -> Option<PaneState> {
    let mut words = command.strip_prefix("pane-state ")?.split(' ');
    let state = PaneState {
        gui: words.next()?.parse().ok()?,
        window: words.next()?.parse().ok()?,
        pane: words.next()?.parse().ok()?,
        focused: match words.next()? {
            "true" => true,
            "false" => false,
            _ => return None,
        },
        seen_ms: match words.next() {
            None => None,
            Some(ms) if ms.bytes().all(|b| b.is_ascii_digit()) => Some(ms.parse().ok()?),
            Some(_) => return None,
        },
    };
    words.next().is_none().then_some(state)
}

pub fn pane_tty(routes: &HashMap<Location, Route>, state: &PaneState) -> Option<Location> {
    let mut matches = routes.iter().filter(|(_, route)| {
        route.wezterm_ids() == Some((Some(state.gui), state.window, state.pane))
    });
    let (tty, _) = matches.next()?;
    matches.next().is_none().then_some(*tty)
}

fn ring_status(status: Status, suspended: bool) -> Status {
    if suspended { Status::Suspended } else { status }
}

pub fn attention_target(rows: &[Target], focused: Option<AgentKey>) -> Option<AgentKey> {
    let rows: Vec<(AgentKey, Status)> = rows
        .iter()
        .filter(|t| t.navigable())
        .map(|t| (t.key, ring_status(t.status, t.suspended)))
        .collect();
    attention_pick(&rows, focused.as_ref())
}

pub fn attention_pick<K: Clone + PartialEq>(
    rows: &[(K, Status)],
    focused: Option<&K>,
) -> Option<K> {
    let start = focused
        .and_then(|key| rows.iter().position(|(k, _)| k == key))
        .map_or(0, |i| i + 1);
    let (mut permission, mut idle, mut working) = (Vec::new(), Vec::new(), Vec::new());
    for step in 0..rows.len() {
        let (key, status) = &rows[(start + step) % rows.len()];
        match status.tone() {
            Tone::Attention => permission.push(key.clone()),
            Tone::Idle => idle.push(key.clone()),
            Tone::Working => working.push(key.clone()),
            Tone::Muted => {}
        }
    }
    let ring = if !permission.is_empty() {
        permission
    } else if !idle.is_empty() {
        idle
    } else {
        working
    };
    ring.into_iter().find(|key| Some(key) != focused)
}

pub fn choose_any(
    view: &LiveView,
    remote: &[RemoteRow],
    selected: Option<&RowId>,
    command: &str,
    attention_only: bool,
) -> Option<RowId> {
    if let Some(id) = command.strip_prefix("focus host:") {
        let key = RemoteKey::from_selector(&format!("host:{id}"))?;
        return remote
            .iter()
            .find(|r| r.key == key)
            .map(|r| RowId::Remote(r.key.clone()));
    }
    let rows: Vec<(RowId, Status)> = federation::merge(&view.targets, remote)
        .into_iter()
        .filter_map(|m| match m {
            federation::Merged::Local(_, t) if !t.navigable() => None,
            federation::Merged::Local(_, t) => {
                Some((RowId::Local(t.key), ring_status(t.status, t.suspended)))
            }
            federation::Merged::Remote(r) if r.json["parent"].is_object() => None,
            federation::Merged::Remote(r) => Some((
                RowId::Remote(r.key.clone()),
                ring_status(Status::from_u8(r.status), r.suspended),
            )),
        })
        .collect();
    if command == "attention" {
        return attention_pick(&rows, selected);
    }
    let cycling = matches!(command, "next" | "prev" | "cycle");
    if !cycling {
        let local = choose(
            view,
            match selected {
                Some(RowId::Local(key)) => Some(*key),
                _ => None,
            },
            command,
        );
        return local.map(RowId::Local);
    }
    let rows: Vec<RowId> = rows
        .into_iter()
        .filter(|(_, status)| !attention_only || *status == Status::Permission)
        .map(|(id, _)| id)
        .collect();
    if rows.is_empty() {
        return None;
    }
    let current = selected.and_then(|id| rows.iter().position(|r| r == id));
    let index = match command {
        "prev" => current.map_or(rows.len() - 1, |i| (i + rows.len() - 1) % rows.len()),
        _ => current.map_or(0, |i| (i + 1) % rows.len()),
    };
    Some(rows[index].clone())
}

pub fn choose(view: &LiveView, selected: Option<AgentKey>, command: &str) -> Option<AgentKey> {
    let rows: Vec<Target> = view
        .targets
        .iter()
        .filter(|t| t.navigable())
        .cloned()
        .collect();
    let rows = &rows;
    if rows.is_empty() {
        return None;
    }
    let current = selected.and_then(|key| rows.iter().position(|t| t.key == key));
    let index = match command {
        "next" | "cycle" => current.map_or(0, |i| (i + 1) % rows.len()),
        "prev" => current.map_or(rows.len() - 1, |i| (i + rows.len() - 1) % rows.len()),
        "attention" => return attention_target(rows, selected),
        _ => {
            return command
                .strip_prefix("focus ")
                .and_then(|id| {
                    rows.iter().find(|t| {
                        let named = match t.key {
                            AgentKey::Process(key) => {
                                id == format!("{}:{}", key.pid, key.starttime)
                                    || id
                                        == format!(
                                            "boot:{:032x}:pid:{}:start:{}",
                                            key.boot, key.pid, key.starttime
                                        )
                            }
                            AgentKey::Reported { serial } => {
                                id == format!("{}:{serial}", t.harness.name())
                            }
                        };
                        named || t.session.as_deref() == Some(id)
                    })
                })
                .map(|t| t.key);
        }
    };
    Some(rows[index].key)
}

pub fn holds_location(key: AgentKey, location: Location) -> bool {
    let Some(key) = key.process() else {
        return false;
    };
    let Ok(Some(stat)) = crate::sys::stat(key.pid) else {
        return false;
    };
    stat.starttime == key.starttime
        && location == Location::Tty(stat.tty)
        && key.boot == crate::process::boot_id()
}

async fn focus(
    key: AgentKey,
    location: Location,
    route: &Route,
    received: Instant,
    raise: bool,
    desktop: (Wm, FocusStrategy),
) -> io::Result<u128> {
    if !holds_location(key, location) {
        return Err(io::Error::other("process lifetime ended"));
    }
    dispatch(desktop, route, received, raise).await
}

async fn dispatch(
    (wm, strategy): (Wm, FocusStrategy),
    route: &Route,
    received: Instant,
    raise: bool,
) -> io::Result<u128> {
    wm.expect_focus_change();
    strategy.dispatch(wm, route, raise).await?;
    Ok(received.elapsed().as_micros())
}

/// How long a focus on an app-granular desktop has to land: a Space switch animates for
/// about 300 ms, and a scripted terminal answers in about 300 ms more.
pub const VERIFY_FOR: Duration = Duration::from_millis(1500);

/// How far past `VERIFY_FOR` a check may still answer: its last poll can start just
/// before the window closes, and one scripted terminal request may take up to a second.
pub const CHECK_SLACK: Duration = Duration::from_millis(1500);

/// Whether the route's app is front-most and every pane of its chain is active.
pub async fn route_landed(wm: Wm, route: &Route) -> bool {
    let front = tokio::task::spawn_blocking(move || wm.frontmost_pid())
        .await
        .ok()
        .flatten();
    if front != Some(route.window.pid) {
        return false;
    }
    for pane in &route.chain {
        if !pane.terminal.is_active(&pane.handle).await.unwrap_or(false) {
            return false;
        }
    }
    true
}

/// Poll `route_landed` until it holds or `until` passes.
pub async fn verify(wm: Wm, route: &Route, until: Instant) -> bool {
    loop {
        if route_landed(wm, route).await {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

pub struct Pending {
    pub address: String,
    pub pid: i64,
    pub dispatch_us: u128,
    pub received: Instant,
    pub deadline: Instant,
}

impl Pending {
    pub fn new(address: String, pid: i64, dispatch_us: u128, received: Instant) -> Pending {
        Pending {
            address,
            pid,
            dispatch_us,
            received,
            deadline: received + Duration::from_millis(500),
        }
    }
}

#[derive(Default)]
pub struct Confirmations {
    pending: Option<Pending>,
    pub failures: u64,
    pub superseded: u64,
    pub samples: VecDeque<serde_json::Value>,
}

impl Confirmations {
    fn push(&mut self, sample: serde_json::Value) {
        if self.samples.len() == 128 {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|p| p.deadline)
    }

    pub fn assume(&mut self, dispatch_us: u128, pid: i64) {
        self.record(dispatch_us, Some(dispatch_us), pid);
    }

    pub fn record(&mut self, dispatch_us: u128, verified_us: Option<u128>, pid: i64) {
        self.push(
            serde_json::json!({"dispatch_us": dispatch_us, "verified_us": verified_us, "pid": pid}),
        );
    }

    pub fn begin(&mut self, next: Pending, active: Option<&str>, now: Instant) {
        if let Some(old) = self.pending.take() {
            self.superseded += 1;
            self.record(old.dispatch_us, None, old.pid);
        }
        if active.is_some_and(|active| crate::wm::addresses_agree(&next.address, active)) {
            self.record(
                next.dispatch_us,
                Some(now.duration_since(next.received).as_micros()),
                next.pid,
            );
            return;
        }
        self.pending = Some(next);
    }

    /// Confirm the pending focus dispatched at `received`, after a pane-level check.
    pub fn confirm_verified(&mut self, received: Instant, now: Instant) -> bool {
        if self.pending.as_ref().is_none_or(|p| p.received != received) {
            return false;
        }
        let Some(p) = self.pending.take() else {
            return false;
        };
        self.record(
            p.dispatch_us,
            Some(now.duration_since(p.received).as_micros()),
            p.pid,
        );
        true
    }

    /// Count the pending focus dispatched at `received` as failed: its check gave up.
    pub fn fail_verified(&mut self, received: Instant) -> Option<Pending> {
        if self.pending.as_ref().is_none_or(|p| p.received != received) {
            return None;
        }
        let p = self.pending.take()?;
        self.failures += 1;
        self.record(p.dispatch_us, None, p.pid);
        Some(p)
    }

    pub fn confirm(&mut self, address: &str, now: Instant) -> bool {
        if self
            .pending
            .as_ref()
            .is_none_or(|p| !crate::wm::addresses_agree(&p.address, address))
        {
            return false;
        }
        let Some(p) = self.pending.take() else {
            return false;
        };
        self.record(
            p.dispatch_us,
            Some(now.duration_since(p.received).as_micros()),
            p.pid,
        );
        true
    }

    pub fn expire(&mut self, now: Instant) -> Option<Pending> {
        if self.pending.as_ref().is_none_or(|p| now < p.deadline) {
            return None;
        }
        let p = self.pending.take()?;
        self.failures += 1;
        self.record(p.dispatch_us, None, p.pid);
        Some(p)
    }
}

type Work = std::pin::Pin<Box<dyn std::future::Future<Output = io::Result<u128>> + Send>>;

struct Request {
    text: String,
    reply: oneshot::Sender<String>,
    received: Instant,
}

pub struct Publish {
    pub focused: watch::Sender<Option<AgentKey>>,
    pub focus_edge: watch::Sender<crate::model::events::Focus>,
    pub samples: watch::Sender<Arc<PaneSample>>,
}

async fn accept(
    listener: crate::ipc::CommandListener,
    tx: mpsc::Sender<Request>,
    queries: mpsc::Sender<crate::model::ingest::Query>,
    classifier: Arc<crate::model::tasks::Classifier>,
) {
    loop {
        let Ok(stream) = listener.accept().await else {
            return;
        };
        let tx = tx.clone();
        let queries = queries.clone();
        let classifier = classifier.clone();
        tokio::spawn(async move {
            let (reader, mut writer) = stream.into_split();
            let mut line = String::new();
            let mut reader = BufReader::new(reader.take(1024));
            if !matches!(
                tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line)).await,
                Ok(Ok(1..))
            ) {
                return;
            }
            if let Some(argument) = line.trim().strip_prefix("explain ") {
                let _ = writer
                    .write_all(
                        crate::explain::run(&queries, argument, &classifier)
                            .await
                            .as_bytes(),
                    )
                    .await;
                return;
            }
            if let Some(argument) = line.trim().strip_prefix("task ") {
                let _ = writer
                    .write_all(
                        crate::explain::set_role(&queries, argument)
                            .await
                            .as_bytes(),
                    )
                    .await;
                return;
            }
            let (reply, response) = oneshot::channel();
            if tx
                .send(Request {
                    text: line.trim().into(),
                    reply,
                    received: Instant::now(),
                })
                .await
                .is_err()
            {
                return;
            }
            if let Ok(result) = response.await {
                let _ = writer.write_all(result.as_bytes()).await;
            }
        });
    }
}

fn spawn_desktop_setup(desktop: &watch::Receiver<Option<Wm>>) {
    let mut found = desktop.clone();
    tokio::spawn(async move {
        let Ok(wm) = found.wait_for(Option::is_some).await.map(|wm| *wm) else {
            return;
        };
        let Some(wm) = wm else {
            return;
        };
        wm.request_accessibility();
        if wm.focus_strategy().is_app_level()
            && let Err(e) = crate::announce::focus_token()
        {
            eprintln!("focus token unavailable, window raising is off: {e}");
        }
    });
}

pub async fn serve(
    listener: crate::ipc::CommandListener,
    mut views: watch::Receiver<Arc<LiveView>>,
    publish: Publish,
    events: mpsc::WeakSender<crate::model::events::Event>,
    queries: mpsc::Sender<crate::model::ingest::Query>,
    link: Link,
    classifier: Arc<crate::model::tasks::Classifier>,
) {
    let Publish {
        focused,
        focus_edge,
        samples,
    } = publish;
    let (desktop_tx, desktop) = watch::channel(None::<Wm>);
    let (tx, mut rx) = mpsc::channel::<Request>(256);
    tokio::spawn(accept(listener, tx, queries, classifier));
    let (maps_tx, mut maps_rx) = watch::channel(Arc::new(Map {
        sampled: Instant::now(),
        routes: HashMap::new(),
        focused: None,
        herdr: HashMap::new(),
    }));
    let changed = Arc::new(tokio::sync::Notify::new());
    let (active_tx, mut active_rx) = watch::channel(None::<String>);
    tokio::spawn(crate::wm::watch_layout(
        changed.clone(),
        active_tx,
        desktop_tx,
    ));
    spawn_desktop_setup(&desktop);
    #[cfg(all(feature = "attention", target_os = "linux"))]
    tokio::spawn(crate::window_context::run(
        views.clone(),
        events.clone(),
        active_rx.clone(),
        desktop.clone(),
    ));
    tokio::spawn(watch_routes(
        maps_tx.clone(),
        desktop.clone(),
        changed,
        samples,
        events,
        link.hub.clone(),
    ));
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Done>();
    let (verified_tx, mut verified_rx) = mpsc::unbounded_channel::<(Instant, bool)>();
    let mut nav = Nav::new(focused, maps_tx, desktop, link, (done_tx, verified_tx));
    loop {
        let target = nav.focus_target();
        focus_edge.send_if_modified(|old| {
            let changed = *old != target;
            *old = target;
            changed
        });
        let confirm_by = nav.deadline().unwrap_or_else(Instant::now);
        tokio::select! {
            _ = tokio::time::sleep_until(confirm_by.into()), if nav.deadline().is_some() => nav.on_deadline(),
            Ok(()) = maps_rx.changed() => {
                let map = maps_rx.borrow_and_update().clone();
                nav.on_map(map, &views.borrow());
            },
            Ok(()) = active_rx.changed() => {
                let map = maps_rx.borrow_and_update().clone();
                let address = active_rx.borrow_and_update().clone();
                nav.on_active_window(map, address, &views.borrow());
            },
            Some(req) = rx.recv() => {
                let view = views.borrow_and_update().clone();
                match commands::parse(&req.text) {
                    Ok(command) => nav.on_command(command, req.reply, req.received, &view),
                    Err(e) => {
                        let _ = req.reply.send(format!("error: {e}\n"));
                    }
                }
            },
            Some((received, landed)) = verified_rx.recv() => nav.on_verified(received, landed),
            Some(done) = done_rx.recv() => {
                let active = active_rx.borrow().clone();
                nav.on_done(done, active);
            }
        }
    }
}

async fn watch_routes(
    maps: watch::Sender<Arc<Map>>,
    desktop: watch::Receiver<Option<Wm>>,
    changed: Arc<tokio::sync::Notify>,
    samples: watch::Sender<Arc<PaneSample>>,
    events: mpsc::WeakSender<crate::model::events::Event>,
    hub: mpsc::Sender<Msg>,
) {
    let mut last = None;
    let mut last_panes = None;
    let mut last_herdr = None;
    let mut failure = None;
    loop {
        let sampled_at = chrono::Utc::now().timestamp_millis();
        let wm = *desktop.borrow();
        let refresh_start = std::time::Instant::now();
        let refreshed = refresh(wm).await;
        crate::counters::add(&crate::counters::ROUTE_REFRESHES, 1);
        crate::counters::since(&crate::counters::ROUTE_REFRESH_US, refresh_start);
        samples.send_replace(Arc::new(PaneSample::from_refresh(sampled_at, &refreshed)));
        let herdr = refreshed
            .as_ref()
            .map_or_else(|_| HashMap::new(), |m| m.herdr.clone());
        if last_herdr.as_ref() != Some(&herdr) {
            last_herdr = Some(herdr.clone());
            let event = crate::model::events::Event::now(
                crate::model::events::EventKind::StatusClaims(crate::model::events::StatusClaims {
                    source: "herdr",
                    claims: herdr,
                }),
            );
            let Some(events) = events.upgrade() else {
                return;
            };
            if events.try_send(event).is_err() {
                last_herdr = None;
            }
        }
        if let Some(map) = publish_refresh(&maps, refreshed, &mut failure) {
            let places: HashMap<Location, crate::model::events::Place> = map
                .routes
                .iter()
                .filter_map(|(tty, route)| Some((*tty, route.place()?)))
                .collect();
            let panes: HashMap<federation::PaneId, Option<crate::model::events::Place>> = map
                .routes
                .values()
                .filter_map(|route| {
                    let (gui, window, pane) = route.wezterm_ids()?;
                    Some(((gui?, window, pane), route.place()))
                })
                .collect();
            if last_panes.as_ref() != Some(&panes) {
                last_panes = Some(panes.clone());
                if hub.try_send(Msg::Panes(panes)).is_err() {
                    last_panes = None;
                }
            }
            if last.as_ref() != Some(&places) {
                last = Some(places.clone());
                let event = crate::model::events::Event::now(
                    crate::model::events::EventKind::Placement(places),
                );
                let Some(events) = events.upgrade() else {
                    return;
                };
                if events.try_send(event).is_err() {
                    last = None;
                }
            }
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = changed.notified() => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    }
}

fn remote_bound(link: &Link, pane: federation::PaneId) -> Option<RemoteKey> {
    let view = link.view.borrow();
    view.rows
        .iter()
        .find(|r| r.pane == Some(pane))
        .map(|r| r.key.clone())
}

pub async fn client(path: &Path, command: &str) -> io::Result<String> {
    use tokio::io::AsyncReadExt;
    let (mut reader, mut writer) = crate::ipc::command_client(path).await?.into_split();
    writer.write_all(format!("{command}\n").as_bytes()).await?;
    let mut response = String::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        reader.read_to_string(&mut response),
    )
    .await??;
    Ok(response)
}
