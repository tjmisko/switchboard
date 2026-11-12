use crate::{
    status::Status,
    federation::{self, RemoteKey, RemoteRow, RowId},
    remote::{Link, Msg},
    live::{LiveView, Target},
    location::Location,
    agents::AgentKey,
    terminal::{Pane, PaneHandle, Terminal, WindowHint},
    wm::{Window, Wm},
};
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{mpsc, oneshot, watch},
};

/// Route: how to reach one location.
#[derive(Clone, Debug)]
pub struct Route {
    pub chain: Vec<Pane>,
    pub window: Window,
}

impl Route {
    pub fn pane(&self) -> &Pane {
        self.chain.last().expect("a route has at least one pane")
    }

    pub fn focused(&self) -> bool {
        self.window.focused && self.chain.iter().all(|p| p.focused)
    }

    pub fn place(&self) -> Option<crate::events::Place> {
        if self.window.workspace == 0 {
            return None;
        }
        let pane = self.pane();
        Some(crate::events::Place {
            workspace: self.window.workspace,
            x: self.window.at.0,
            y: self.window.at.1,
            tab: pane.tab,
            col: pane.col,
            row: pane.row,
        })
    }

    fn wezterm_ids(&self) -> Option<(Option<i64>, u64, u64)> {
        self.chain.iter().find_map(|pane| match &pane.handle {
            PaneHandle::WezTerm {
                gui, window, pane, ..
            } => Some((*gui, *window, *pane)),
            _ => None,
        })
    }
}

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

/// Native app activation cannot tell a GUI's several mux windows apart; an
/// Accessibility window address names the window, so only app-level routes need this.
pub fn multi_window(app_granular: bool, routes: &HashMap<Location, Route>, route: &Route) -> bool {
    if !app_granular || route.window.address.starts_with("ax:") {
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

fn is_app_wildcard(window: &Window) -> bool {
    window.tag.as_deref() == Some(format!("[sbw:{}:*]", window.pid).as_str())
}

fn hint_matches(hint: &WindowHint, window: &Window) -> bool {
    match hint {
        WindowHint::Tag(tag) => {
            // An app-granular window stands for every mux window of its GUI: `[sbw:GUI:*]`
            // Only the daemon's own window may carry it; a client-set tag must not.
            if is_app_wildcard(window) {
                return tag.starts_with(&format!("[sbw:{}:", window.pid));
            }
            let tag = tag.replacen("[sbw:*:", &format!("[sbw:{}:", window.pid), 1);
            window.title.ends_with(&tag) || window.tag.as_deref() == Some(tag.as_str())
        }
        WindowHint::Pid(pid) => window.pid == *pid,
        WindowHint::HostTty(_) => false,
    }
}

fn resolve(
    pane: &Pane,
    panes: &[Pane],
    windows: &[Window],
    depth: usize,
    seen: &mut Vec<i32>,
) -> Option<Route> {
    let WindowHint::HostTty(host) = &pane.window else {
        // The app-level window also matches; a single exact window beats it, and
        // when several exact windows claim the pane (equal markers) it stands in.
        let (wild, exact): (Vec<&Window>, Vec<&Window>) =
            windows.iter().filter(|w| hint_matches(&pane.window, w)).partition(|w| is_app_wildcard(w));
        let window = match (&exact[..], &wild[..]) {
            ([window], _) | (_, [window]) => *window,
            _ => return None,
        };
        return Some(Route {
            chain: vec![pane.clone()],
            window: window.clone(),
        });
    };
    if depth >= 2 || seen.contains(host) {
        return None;
    }
    seen.push(pane.tty);
    let mut hosts = panes.iter().filter(|p| p.tty == *host);
    let (Some(outer), None) = (hosts.next(), hosts.next()) else {
        return None;
    };
    let mut route = resolve(outer, panes, windows, depth + 1, seen)?;
    route.chain.push(pane.clone());
    Some(route)
}

pub fn route_for_address(
    routes: &HashMap<Location, Route>,
    address: Option<&str>,
    current: Option<Location>,
) -> Option<Location> {
    let address = address?;
    let on = |address: &str| -> Vec<Location> {
        routes.iter().filter(|(_, route)| route.window.address == address).map(|(tty, _)| *tty).collect()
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
        return ttys.first().copied().or(current);
    }
    let mut focused = ttys
        .iter()
        .filter(|tty| routes[tty].chain.iter().all(|p| p.focused));
    if let (Some(tty), None) = (focused.next(), focused.next()) {
        return Some(*tty);
    }
    current.filter(|tty| ttys.contains(tty)).or(ttys.first().copied())
}

pub fn join(panes: &[Pane], windows: &[Window]) -> HashMap<Location, Route> {
    let mut out = HashMap::new();
    for pane in panes {
        if let Some(route) = resolve(pane, panes, windows, 0, &mut Vec::new()) {
            out.insert(pane.location(), route);
        }
    }
    out
}

pub fn idle_hint(title: &str) -> bool {
    title.trim().starts_with('✳')
}

const HINT_AFTER: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct IdleHints {
    idle_since: HashMap<Location, Instant>,
    sent: HashMap<Location, i64>,
}

impl IdleHints {
    pub fn observe(
        &mut self,
        tty: Location,
        idle: bool,
        status: Status,
        status_since: i64,
        now: Instant,
        now_ms: i64,
    ) -> bool {
        if !idle {
            self.idle_since.remove(&tty);
            return false;
        }
        let since = *self.idle_since.entry(tty).or_insert(now);
        if status != Status::Working || now.duration_since(since) < HINT_AFTER {
            return false;
        }
        if now_ms.saturating_sub(status_since) < HINT_AFTER.as_millis() as i64 {
            return false;
        }
        if self.sent.get(&tty) == Some(&status_since) {
            return false;
        }
        self.sent.insert(tty, status_since);
        true
    }

    pub fn unsend(&mut self, tty: Location) {
        self.sent.remove(&tty);
    }

    pub fn retain(&mut self, live: impl Fn(Location) -> bool) {
        self.idle_since.retain(|tty, _| live(*tty));
        self.sent.retain(|tty, _| live(*tty));
    }
}

#[derive(Clone)]
struct Map {
    sampled: Instant,
    routes: HashMap<Location, Route>,
    focused: Option<Location>,
    herdr: HashMap<Location, Status>,
}

#[cfg(target_os = "linux")]
fn last_good_scan(result: io::Result<crate::herdr::Scan>) -> Option<crate::herdr::Scan> {
    static LAST: std::sync::LazyLock<std::sync::Mutex<crate::terminal::LastGood<crate::herdr::Scan>>> =
        std::sync::LazyLock::new(|| {
            std::sync::Mutex::new(crate::terminal::LastGood::new(Duration::from_secs(10)))
        });
    let fresh = result.is_ok();
    let mut scan = LAST.lock()
        .unwrap_or_else(|e| e.into_inner())
        .take("herdr", result, Instant::now())?;
    if !fresh {
        for pane in &mut scan.panes {
            pane.title.clear();
        }
    }
    Some(scan)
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
    Some((route, now.saturating_duration_since(sampled) > Duration::from_secs(5)))
}

#[cfg(target_os = "linux")]
async fn os_panes(windows: &[Window], panes: &mut Vec<Pane>) -> io::Result<HashMap<Location, Status>> {
    if let Ok(found) = Terminal::Kitty.panes(windows).await {
        panes.extend(found);
    }
    for terminal in [Terminal::Foot, Terminal::Alacritty] {
        if terminal.available() {
            panes.extend(terminal.panes(windows).await?);
        }
    }
    if Terminal::Tmux.available()
        && let Some(tmux) =
            crate::terminal::last_good_panes("tmux", Terminal::Tmux.panes(windows).await)
    {
        panes.extend(tmux);
    }
    let mut herdr = HashMap::new();
    if Terminal::Herdr.available()
        && let Some(scan) = last_good_scan(crate::herdr::scan().await)
    {
        panes.extend(scan.panes);
        herdr = scan
            .status
            .into_iter()
            .map(|(tty, status)| (Location::Tty(tty), Status::from_u8(status)))
            .collect();
    }
    Ok(herdr)
}

#[cfg(target_os = "macos")]
async fn os_panes(windows: &[Window], panes: &mut Vec<Pane>) -> io::Result<HashMap<Location, Status>> {
    if Terminal::AppleTerminal.available()
        && let Some(apple) =
            crate::terminal::last_good_panes("apple-terminal", Terminal::AppleTerminal.panes(windows).await)
    {
        panes.extend(apple);
    }
    Ok(HashMap::new())
}

async fn refresh() -> io::Result<Map> {
    let sampled = Instant::now();
    let windows = match Wm::detect() {
        Some(wm) => wm.windows().await?,
        None => Vec::new(),
    };
    let mut panes = Terminal::WezTerm.panes(&windows).await?;
    let herdr = os_panes(&windows, &mut panes).await?;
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

pub fn attention_pick<K: Clone + PartialEq>(rows: &[(K, Status)], focused: Option<&K>) -> Option<K> {
    let start = focused
        .and_then(|key| rows.iter().position(|(k, _)| k == key))
        .map_or(0, |i| i + 1);
    let (mut permission, mut idle, mut working) = (Vec::new(), Vec::new(), Vec::new());
    for step in 0..rows.len() {
        let (key, status) = &rows[(start + step) % rows.len()];
        match status {
            Status::Permission => permission.push(key.clone()),
            Status::Idle => idle.push(key.clone()),
            Status::Working | Status::Delegating => working.push(key.clone()),
            Status::Unknown | Status::Suspended | Status::Limited => {}
        }
    }
    let ring = if !permission.is_empty() {
        [permission, idle].concat()
    } else if !idle.is_empty() {
        [idle, working].concat()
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
        return remote.iter().find(|r| r.key == key).map(|r| RowId::Remote(r.key.clone()));
    }
    let rows: Vec<(RowId, Status)> = federation::merge(&view.targets, remote)
        .into_iter()
        .filter_map(|m| match m {
            federation::Merged::Local(_, t) if !t.navigable() => None,
            federation::Merged::Local(_, t) => Some((RowId::Local(t.key), ring_status(t.status, t.suspended))),
            federation::Merged::Remote(r) => {
                Some((RowId::Remote(r.key.clone()), ring_status(Status::from_u8(r.status), r.suspended)))
            }
        })
        .collect();
    if command == "attention" {
        return attention_pick(&rows, selected);
    }
    let cycling = matches!(command, "next" | "prev" | "cycle");
    if !cycling {
        let local = choose(view, match selected {
            Some(RowId::Local(key)) => Some(*key),
            _ => None,
        }, command);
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
    let rows: Vec<Target> = view.targets.iter().filter(|t| t.navigable()).cloned().collect();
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
) -> io::Result<u128> {
    if !holds_location(key, location) {
        return Err(io::Error::other("process lifetime ended"));
    }
    dispatch(route, received, raise).await
}

/// Best effort: only a WezTerm that loads `integrations/wezterm/switchboard.lua` answers.
async fn raise_window(route: &Route, raise: bool) {
    let Some(tty) = raise_tty(route, raise) else {
        return;
    };
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let _ = tokio::task::spawn_blocking(move || {
        let token = crate::announce::focus_token().ok()?;
        let path = crate::announce::tty_path(tty)?;
        crate::announce::write_to(&path, &crate::announce::focus_var(&token, &nonce.to_string())).ok()
    })
    .await;
}

fn app_granular() -> bool {
    Wm::detect().is_some_and(Wm::app_granular)
}

async fn focus_window(wm: Option<Wm>, address: &str) -> io::Result<()> {
    match wm {
        Some(wm) => wm.focus(address).await,
        None => Err(io::Error::new(io::ErrorKind::Unsupported, "no window manager")),
    }
}

async fn dispatch(route: &Route, received: Instant, raise: bool) -> io::Result<u128> {
    let wm = Wm::detect();
    if let Some(wm) = wm
        && wm.app_granular()
    {
        wm.expect_focus_change();
    }
    let panes = async {
        for pane in &route.chain {
            pane.terminal.activate(&pane.handle).await?;
        }
        Ok::<(), io::Error>(())
    };
    if app_granular() {
        // The pane first, so the app activation brings forward the window that holds it.
        panes.await?;
        // A terminal that raises its own window has activated itself; activating it
        // again could bring forward its front window on the current Space instead.
        if !route.chain.iter().any(|pane| pane.terminal.raises_own_window()) {
            focus_window(wm, &route.window.address).await?;
        }
    } else {
        tokio::try_join!(panes, focus_window(wm, &route.window.address))?;
    }
    raise_window(route, raise).await;
    Ok(received.elapsed().as_micros())
}

/// How long a focus on an app-granular desktop has to land: a Space switch animates for
/// about 300 ms, and a scripted terminal answers in about 300 ms more.
pub const VERIFY_FOR: Duration = Duration::from_millis(1500);

/// How far past `VERIFY_FOR` a check may still answer: its last poll can start just
/// before the window closes, and one scripted terminal request may take up to a second.
pub const CHECK_SLACK: Duration = Duration::from_millis(1500);

/// Whether the route's app is front-most and each pane of its chain has the keyboard
/// within its terminal: the pane-level check that an app-level address cannot make.
pub async fn route_landed(route: &Route) -> bool {
    let front = match Wm::detect() {
        Some(wm) => tokio::task::spawn_blocking(move || wm.frontmost_pid()).await.ok().flatten(),
        None => None,
    };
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
pub async fn verify(route: &Route, until: Instant) -> bool {
    loop {
        if route_landed(route).await {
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

    pub fn record(&mut self, dispatch_us: u128, verified_us: Option<u128>, pid: i64) {
        self.push(serde_json::json!({"dispatch_us": dispatch_us, "verified_us": verified_us, "pid": pid}));
    }

    pub fn begin(&mut self, next: Pending, active: Option<&str>, now: Instant) {
        if let Some(old) = self.pending.take() {
            self.superseded += 1;
            self.record(old.dispatch_us, None, old.pid);
        }
        if active.is_some_and(|active| crate::wm::addresses_agree(&next.address, active)) {
            self.record(next.dispatch_us, Some(now.duration_since(next.received).as_micros()), next.pid);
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
        self.record(p.dispatch_us, Some(now.duration_since(p.received).as_micros()), p.pid);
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
        if self.pending.as_ref().is_none_or(|p| !crate::wm::addresses_agree(&p.address, address)) {
            return false;
        }
        let Some(p) = self.pending.take() else {
            return false;
        };
        self.record(p.dispatch_us, Some(now.duration_since(p.received).as_micros()), p.pid);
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

struct Done {
    reply: oneshot::Sender<String>,
    result: io::Result<u128>,
    address: Option<String>,
    route: Option<Route>,
    pid: i64,
    local: Option<AgentKey>,
    remote: Option<RemoteKey>,
    received: Instant,
}

struct Request {
    text: String,
    reply: oneshot::Sender<String>,
    received: Instant,
}

pub async fn serve(
    listener: UnixListener,
    mut views: watch::Receiver<Arc<LiveView>>,
    focused: watch::Sender<Option<AgentKey>>,
    focus_edge: watch::Sender<crate::events::Focus>,
    events: mpsc::WeakSender<crate::events::Event>,
    queries: mpsc::Sender<crate::ingest::Query>,
    link: Link,
) {
    if app_granular()
        && let Err(e) = crate::announce::focus_token()
    {
        eprintln!("focus token unavailable, window raising is off: {e}");
    }
    let (tx, mut rx) = mpsc::channel::<Request>(256);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
            let queries = queries.clone();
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
                        .write_all(crate::explain::run(&queries, argument).await.as_bytes())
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
    });
    let (maps_tx, mut maps_rx) = watch::channel(Arc::new(Map {
        sampled: Instant::now(),
        routes: HashMap::new(),
        focused: None,
        herdr: HashMap::new(),
    }));
    let changed = Arc::new(tokio::sync::Notify::new());
    let (active_tx, mut active_rx) = watch::channel(None::<String>);
    tokio::spawn(crate::wm::watch_layout(changed.clone(), active_tx));
    let hub = link.hub.clone();
    let refresh_tx = maps_tx.clone();
    let hint_views = views.clone();
    tokio::spawn(async move {
        let mut hints = IdleHints::default();
        let mut last = None;
        let mut last_panes = None;
        let mut last_herdr = None;
        let mut failure = None;
        loop {
            let sampled_at = chrono::Utc::now().timestamp_millis();
            let refreshed = refresh().await;
            let targets = hint_views.borrow().targets.clone();
            for target in targets
                .iter()
                .filter(|t| t.harness == crate::harness::Harness::Codex)
            {
                let Some(session) = &target.session else {
                    continue;
                };
                let route = refreshed
                    .as_ref()
                    .ok()
                    .and_then(|m| m.routes.get(&target.location?));
                let (pane, blocked) = route.map_or((String::new(), None), |route| {
                    (
                        format!("{:?}", route.pane().handle),
                        crate::codex::title_blocked(&route.pane().title),
                    )
                });
                let Some(events) = events.upgrade() else {
                    return;
                };
                if events
                    .send(crate::events::Event {
                        at: sampled_at,
                        kind: crate::events::EventKind::CodexTitle(crate::events::CodexTitle {
                            key: target.key,
                            session: session.clone(),
                            pane,
                            blocked,
                        }),
                    })
                    .await
                    .is_err()
                {
                    return;
                }
            }
            let herdr = refreshed
                .as_ref()
                .map_or_else(|_| HashMap::new(), |m| m.herdr.clone());
            if last_herdr.as_ref() != Some(&herdr) {
                last_herdr = Some(herdr.clone());
                let event = crate::events::Event::now(crate::events::EventKind::HerdrStatus(herdr));
                let Some(events) = events.upgrade() else {
                    return;
                };
                if events.try_send(event).is_err() {
                    last_herdr = None;
                }
            }
            if let Some(map) = publish_refresh(&refresh_tx, refreshed, &mut failure) {
                let now = Instant::now();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let view = hint_views.borrow().clone();
                hints.retain(|tty| map.routes.contains_key(&tty));
                for target in &view.targets {
                    let Some(location) = target.location else {
                        continue;
                    };
                    let Some(route) = map.routes.get(&location) else {
                        continue;
                    };
                    if target.harness != crate::harness::Harness::Claude {
                        continue;
                    }
                    if target.suspended {
                        continue;
                    }
                    let idle = idle_hint(&route.pane().title);
                    if !hints.observe(location, idle, target.status, target.status_since, now, now_ms) {
                        continue;
                    }
                    let Some(session) = target.session.clone() else {
                        hints.unsend(location);
                        continue;
                    };
                    let Some(events) = events.upgrade() else {
                        return;
                    };
                    let event = crate::events::Event {
                        at: now_ms,
                        kind: crate::events::EventKind::Hook(crate::events::Hook {
                            key: Some(target.key),
                            session,
                            writer: String::new(),
                            correlation: None,
                            action: crate::events::Action::RunEnd,
                            user_input: false,
                            label: None,
                            tool: None,
                            hint: true,
                        }),
                    };
                    if events.try_send(event).is_err() {
                        hints.unsend(location);
                    }
                }
                let places: HashMap<Location, crate::events::Place> = map
                    .routes
                    .iter()
                    .filter_map(|(tty, route)| Some((*tty, route.place()?)))
                    .collect();
                let panes: HashMap<federation::PaneId, Option<crate::events::Place>> = map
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
                    let event =
                        crate::events::Event::now(crate::events::EventKind::Placement(places));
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
    });
    let mut map = maps_rx.borrow().clone();
    let mut selected = None;
    let mut selected_remote: Option<RemoteKey> = None;
    let mut observed_remote: Option<RemoteKey> = None;
    let mut confirmations = Confirmations::default();
    let mut max_queue = 0;
    let mut in_flight = 0usize;
    let mut stale_route = 0u64;
    let mut attention_only = false;
    let mut last_completed = Instant::now();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Done>();
    let (verified_tx, mut verified_rx) = mpsc::unbounded_channel::<(Instant, bool)>();
    let mut verifying: Option<tokio::task::AbortHandle> = None;
    let mut last_gate: Option<oneshot::Receiver<()>> = None;
    loop {
        let target = match *focused.borrow() {
            Some(key) => crate::events::Focus::Local(key),
            None => observed_remote
                .clone()
                .map_or(crate::events::Focus::None, crate::events::Focus::Remote),
        };
        focus_edge.send_if_modified(|old| {
            let changed = *old != target;
            *old = target;
            changed
        });
        let confirm_by = confirmations.deadline().unwrap_or_else(Instant::now);
        tokio::select! {
            _ = tokio::time::sleep_until(confirm_by.into()), if confirmations.deadline().is_some() => {
                if let Some(p) = confirmations.expire(Instant::now()) {
                    eprintln!("focus not confirmed for pid {} window {}", p.pid, p.address);
                }
            },
            Ok(()) = maps_rx.changed() => {
                map = maps_rx.borrow_and_update().clone();
                if in_flight == 0 && map.sampled > last_completed {
                    selected = map.focused.and_then(|tty| views.borrow().targets.iter().find(|t| t.location == Some(tty)).map(|t| t.key));
                    focused.send_if_modified(|old| { let changed = *old != selected; *old = selected; changed });
                    observed_remote = match selected {
                        Some(_) => None,
                        None => map.focused
                            .and_then(|tty| map.routes.get(&tty)?.wezterm_ids())
                            .and_then(|(gui, window, pane)| remote_bound(&link, (gui?, window, pane))),
                    };
                    selected_remote = match selected {
                        Some(_) => None,
                        None => map.focused
                            .and_then(|tty| map.routes.get(&tty)?.wezterm_ids())
                            .and_then(|(gui, window, pane)| remote_bound(&link, (gui?, window, pane))),
                    };
                }
            },
            Ok(()) = active_rx.changed() => {
                map = maps_rx.borrow_and_update().clone();
                let address = active_rx.borrow_and_update().clone();
                // An app-granular desktop confirms at pane level instead (`verify`).
                if let Some(address) = address.as_ref().filter(|_| !app_granular()) {
                    confirmations.confirm(address, Instant::now());
                }
                let current = selected.and_then(|k| views.borrow().targets.iter().find(|t| t.key == k).and_then(|t| t.location));
                let tty = route_for_address(&map.routes, address.as_deref(), current);
                let mut next = (*map).clone();
                next.focused = tty;
                map = Arc::new(next);
                maps_tx.send_replace(map.clone());
                let observed = tty.and_then(|tty| views.borrow().targets.iter().find(|t| t.location == Some(tty)).map(|t| t.key));
                last_completed = Instant::now();
                focused.send_if_modified(|old| { let changed = *old != observed; *old = observed; changed });
                observed_remote = match observed {
                    Some(_) => None,
                    None => tty
                        .and_then(|tty| map.routes.get(&tty)?.wezterm_ids())
                        .and_then(|(gui, window, pane)| remote_bound(&link, (gui?, window, pane))),
                };
                if in_flight > 0 {
                    continue;
                }
                selected = observed;
                selected_remote = match selected {
                    Some(_) => None,
                    None => tty
                        .and_then(|tty| map.routes.get(&tty)?.wezterm_ids())
                        .and_then(|(gui, window, pane)| remote_bound(&link, (gui?, window, pane))),
                };
            },
            Some(req) = rx.recv() => {
                let view = views.borrow_and_update().clone();
                if req.text == "metrics" {
                    let received = crate::collector::RECEIVED.load(std::sync::atomic::Ordering::Relaxed);
                    let dropped = crate::collector::DROPPED.load(std::sync::atomic::Ordering::Relaxed);
                    let malformed = crate::collector::MALFORMED.load(std::sync::atomic::Ordering::Relaxed);
                    let provider_received = crate::provider::RECEIVED.load(std::sync::atomic::Ordering::Relaxed);
                    let provider_rejected = crate::provider::REJECTED.load(std::sync::atomic::Ordering::Relaxed);
                    let _ = req.reply.send(format!("{}\n", serde_json::json!({"samples": confirmations.samples, "failures": confirmations.failures, "superseded": confirmations.superseded, "stale_route": stale_route,
                        "max_queue": max_queue, "route_count": map.routes.len(),
                        "routes": map.routes.iter().map(|(tty,r)| serde_json::json!({"tty": tty.tty(), "pane": r.wezterm_ids().map(|i| i.2), "window": r.wezterm_ids().map(|i| i.1), "address": r.window.address})).collect::<Vec<_>>(),
                        "received": received, "dropped": dropped, "malformed": malformed,
                        "provider_received": provider_received, "provider_rejected": provider_rejected})));
                    continue;
                }
                if req.text.starts_with("pane-state ") {
                    let Some(state) = parse_pane_state(&req.text) else {
                        let _ = req.reply.send("error: usage: pane-state GUI WINDOW PANE true|false\n".into());
                        continue;
                    };
                    if let Some(tty) = pane_tty(&map.routes, &state) {
                        let key = views.borrow().targets.iter().find(|t| t.location == Some(tty)).map(|t| t.key);
                        let current = selected.and_then(|k| views.borrow().targets.iter().find(|t| t.key == k).and_then(|t| t.location));
                        let next = match (state.focused, key) {
                            (true, key) => Some(key),
                            (false, _) if current == Some(tty) => Some(None),
                            _ => None,
                        };
                        if let Some(next) = next {
                            last_completed = Instant::now();
                            focused.send_if_modified(|old| { let changed = *old != next; *old = next; changed });
                            if in_flight == 0 {
                                selected = next;
                            }
                        }
                    }
                    let bound = remote_bound(&link, (state.gui, state.window, state.pane));
                    if state.focused {
                        observed_remote = match *focused.borrow() {
                            Some(_) => None,
                            None => bound.clone(),
                        };
                    } else if bound.is_some() && observed_remote == bound {
                        observed_remote = None;
                    }
                    if in_flight > 0 {
                        let _ = req.reply.send("ok\n".into());
                        continue;
                    }
                    if state.focused {
                        selected_remote = bound;
                    } else if bound.is_some() && selected_remote == bound {
                        selected_remote = None;
                    }
                    let _ = req.reply.send("ok\n".into());
                    continue;
                }
                if req.text.starts_with("pane-bind ") {
                    let Some((value, pane)) = federation::parse_pane_bind(&req.text) else {
                        let _ = req.reply.send("error: usage: pane-bind VALUE GUI WINDOW PANE\n".into());
                        continue;
                    };
                    let hub = link.hub.clone();
                    let client = req.reply;
                    tokio::spawn(async move {
                        let (reply, answer) = oneshot::channel();
                        let sent = hub.try_send(Msg::Bind { value, pane, reply }).is_ok();
                        let result = match sent {
                            true => tokio::time::timeout(Duration::from_secs(2), answer).await.ok().and_then(Result::ok),
                            false => None,
                        };
                        let _ = client.send(match result {
                            Some(Ok(())) => "ok\n".into(),
                            Some(Err(e)) => format!("error: {e}\n"),
                            None => "error: federation unavailable\n".into(),
                        });
                    });
                    continue;
                }
                if req.text == "mode all" || req.text == "mode attention" {
                    attention_only = req.text == "mode attention";
                    let _ = req.reply.send("ok\n".into());
                    continue;
                }
                if req.text == "list" {
                    let _ = req.reply.send(format!("{}\n", view.json()));
                    continue;
                }
                let filtered;
                let candidates = if attention_only && matches!(req.text.as_str(), "next" | "prev" | "cycle") {
                    filtered = LiveView { version: view.version, generated_at: view.generated_at,
                        omitted: view.omitted,
                        targets: view.targets.iter().filter(|t| ring_status(t.status, t.suspended) == Status::Permission).cloned().collect() };
                    &filtered
                } else { &view };
                let remote = link.view.borrow().clone();
                let federated = !remote.rows.is_empty() || selected_remote.is_some() || req.text.starts_with("focus host:");
                let chosen = if federated {
                    let cursor = selected_remote.clone().map(RowId::Remote).or(selected.map(RowId::Local));
                    choose_any(&view, &remote.rows, cursor.as_ref(), &req.text, attention_only)
                } else {
                    choose(candidates, selected, &req.text).map(RowId::Local)
                };
                let Some(chosen) = chosen else {
                    let _ = req.reply.send("error: target unavailable or unknown command\n".into()); continue;
                };
                let mut address = None;
                let mut verify_route = None;
                let received = req.received;
                let (work, pid, local, remote_key): (Work, i64, Option<AgentKey>, Option<RemoteKey>) = match &chosen {
                    RowId::Local(key) => {
                        selected = Some(*key);
                        selected_remote = None;
                        let key = *key;
                        let location = view.targets.iter().find(|t| t.key == key).and_then(|t| t.location);
                        let routed = location.and_then(|location| {
                            route_for_command(&map.routes, location, map.sampled, Instant::now())
                                .map(|found| (location, found))
                        });
                        let work: Work = match routed {
                            Some((location, (route, stale))) => {
                                stale_route += u64::from(stale);
                                address = Some(route.window.address.clone());
                                verify_route = Some(route.clone());
                                let raise = multi_window(app_granular(), &map.routes, route);
                                let route = route.clone();
                                Box::pin(async move { focus(key, location, &route, received, raise).await })
                            }
                            None => Box::pin(async { Err(io::Error::other("terminal/window route unavailable")) }),
                        };
                        (work, i64::from(key.parts().0), Some(key), None)
                    }
                    RowId::Remote(key) => {
                        selected = None;
                        selected_remote = Some(key.clone());
                        let pane = remote.rows.iter().find(|r| r.key == *key).and_then(|r| r.pane);
                        let route = pane.and_then(|(gui, window, pane)| {
                            let state = PaneState { gui, window, pane, focused: false };
                            route_for_command(&map.routes, pane_tty(&map.routes, &state)?, map.sampled, Instant::now())
                        }).map(|(route, stale)| { stale_route += u64::from(stale); route.clone() });
                        let work: Work = match (pane, route) {
                            (None, _) => Box::pin(async { Err(io::Error::other("remote session is not bound to a local pane")) }),
                            (_, None) => Box::pin(async { Err(io::Error::other("terminal/window route unavailable")) }),
                            (_, Some(route)) => {
                                address = Some(route.window.address.clone());
                                verify_route = Some(route.clone());
                                let raise = multi_window(app_granular(), &map.routes, &route);
                                Box::pin(async move { dispatch(&route, received, raise).await })
                            }
                        };
                        (work, key.pid, None, Some(key.clone()))
                    }
                };
                let (release, queued) = oneshot::channel::<()>();
                let wait = last_gate.replace(queued);
                let done = done_tx.clone();
                let reply = req.reply;
                in_flight += 1;
                max_queue = max_queue.max(in_flight);
                tokio::spawn(async move {
                    if let Some(wait) = wait {
                        let _ = wait.await;
                    }
                    let result = work.await;
                    let _ = done.send(Done { reply, result, address, route: verify_route, pid, local, remote: remote_key, received });
                    let _ = release.send(());
                });
            },
            Some((received, landed)) = verified_rx.recv() => {
                if landed {
                    confirmations.confirm_verified(received, Instant::now());
                } else if let Some(p) = confirmations.fail_verified(received) {
                    eprintln!("focus did not land for pid {} window {}", p.pid, p.address);
                }
            },
            Some(done) = done_rx.recv() => {
                in_flight -= 1;
                last_completed = Instant::now();
                let Done { reply, result, address, route, pid, local, remote, received } = done;
                let _ = reply.send(match result {
                    Ok(dispatch_us) => {
                        focused.send_if_modified(|old| { let changed = *old != local; *old = local; changed });
                        observed_remote = remote;
                        let reports_focus = Wm::detect().is_some_and(Wm::reports_focus);
                        match (address, route) {
                            (Some(address), Some(route)) if app_granular() => {
                                // The check's own answer settles it; the deadline only backstops
                                // a check that never answers. Its window starts now, not at
                                // receipt, so a dispatch that queued still gets the full window.
                                let mut pending = Pending::new(address, pid, dispatch_us, received);
                                let until = Instant::now() + VERIFY_FOR;
                                pending.deadline = until + CHECK_SLACK;
                                confirmations.begin(pending, None, Instant::now());
                                let verified = verified_tx.clone();
                                if let Some(previous) = verifying.take() {
                                    previous.abort();
                                }
                                verifying = Some(tokio::spawn(async move {
                                    let _ = verified.send((received, verify(&route, until).await));
                                }).abort_handle());
                            }
                            (Some(address), _) if reports_focus => {
                                let active = active_rx.borrow().clone();
                                confirmations.begin(Pending::new(address, pid, dispatch_us, received), active.as_deref(), Instant::now());
                            }
                            _ => confirmations.record(dispatch_us, Some(dispatch_us), pid),
                        }
                        "ok\n".into()
                    },
                    Err(e) => { confirmations.failures += 1; format!("error: {e}\n") }
                });
            }
        }
    }
}

fn remote_bound(link: &Link, pane: federation::PaneId) -> Option<RemoteKey> {
    let view = link.view.borrow();
    view.rows.iter().find(|r| r.pane == Some(pane)).map(|r| r.key.clone())
}

pub async fn client(path: &Path, command: &str) -> io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut stream = UnixStream::connect(path).await?;
    stream.write_all(format!("{command}\n").as_bytes()).await?;
    let mut response = String::new();
    tokio::time::timeout(
        Duration::from_secs(10),
        stream.read_to_string(&mut response),
    )
    .await??;
    Ok(response)
}
