use crate::{
    live::{LiveView, Target},
    process::ProcessKey,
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

fn hint_matches(hint: &WindowHint, window: &Window) -> bool {
    match hint {
        WindowHint::Tag(tag) => {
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
        let mut matches = windows.iter().filter(|w| hint_matches(&pane.window, w));
        let (Some(window), None) = (matches.next(), matches.next()) else {
            return None;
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

pub fn join(panes: &[Pane], windows: &[Window]) -> HashMap<i32, Route> {
    let mut out = HashMap::new();
    for pane in panes {
        if let Some(route) = resolve(pane, panes, windows, 0, &mut Vec::new()) {
            out.insert(pane.tty, route);
        }
    }
    out
}

struct Map {
    sampled: Instant,
    routes: HashMap<i32, Route>,
    focused: Option<i32>,
    herdr: HashMap<i32, u8>,
}

async fn refresh() -> io::Result<Map> {
    let sampled = Instant::now();
    let windows = Wm::detect().windows().await?;
    let mut panes = Vec::new();
    for terminal in [Terminal::WezTerm, Terminal::Kitty] {
        match terminal.panes(&windows).await {
            Ok(found) => panes.extend(found),
            Err(e) if terminal == Terminal::WezTerm => return Err(e),
            Err(_) => {}
        }
    }
    for terminal in [Terminal::Foot, Terminal::Alacritty] {
        if terminal.available() {
            panes.extend(terminal.panes(&windows).await?);
        }
    }
    if Terminal::Tmux.available()
        && let Ok(tmux) = Terminal::Tmux.panes(&windows).await
    {
        panes.extend(tmux);
    }
    let mut herdr = HashMap::new();
    if Terminal::Herdr.available()
        && let Ok(scan) = crate::herdr::scan().await
    {
        panes.extend(scan.panes);
        herdr = scan.status;
    }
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

pub fn pane_tty(routes: &HashMap<i32, Route>, state: &PaneState) -> Option<i32> {
    let mut matches = routes.iter().filter(|(_, route)| {
        route.wezterm_ids() == Some((Some(state.gui), state.window, state.pane))
    });
    let (tty, _) = matches.next()?;
    matches.next().is_none().then_some(*tty)
}

pub fn attention_target(rows: &[Target], focused: Option<ProcessKey>) -> Option<ProcessKey> {
    let start = focused
        .and_then(|key| rows.iter().position(|t| t.key == key))
        .map_or(0, |i| i + 1);
    let (mut permission, mut idle, mut working) = (Vec::new(), Vec::new(), Vec::new());
    for step in 0..rows.len() {
        let row = &rows[(start + step) % rows.len()];
        match row.status {
            3 => permission.push(row.key),
            2 => idle.push(row.key),
            1 | 4 => working.push(row.key),
            _ => {}
        }
    }
    let ring = if !permission.is_empty() {
        [permission, idle].concat()
    } else if !idle.is_empty() {
        [idle, working].concat()
    } else {
        working
    };
    ring.into_iter().find(|key| Some(*key) != focused)
}

pub fn choose(view: &LiveView, selected: Option<ProcessKey>, command: &str) -> Option<ProcessKey> {
    let rows = &view.targets;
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
                        id == format!("{}:{}", t.key.pid, t.key.starttime)
                            || id
                                == format!(
                                    "boot:{:032x}:pid:{}:start:{}",
                                    t.key.boot, t.key.pid, t.key.starttime
                                )
                            || t.session.as_deref() == Some(id)
                    })
                })
                .map(|t| t.key);
        }
    };
    Some(rows[index].key)
}

async fn focus(
    key: ProcessKey,
    tty: i32,
    route: &Route,
    received: Instant,
) -> io::Result<(u128, u128)> {
    let stat = procfs::process::Process::new(key.pid)
        .and_then(|p| p.stat())
        .map_err(io::Error::other)?;
    if stat.starttime != key.starttime
        || stat.tty_nr != tty
        || key.boot != crate::process::boot_id()
    {
        return Err(io::Error::other("process lifetime ended"));
    }
    for pane in &route.chain {
        pane.terminal.activate(&pane.handle).await?;
    }
    let wm = Wm::detect();
    wm.focus(&route.window.address).await?;
    let dispatched = received.elapsed().as_micros();
    let mut active = true;
    for pane in &route.chain {
        active &= pane.terminal.is_active(&pane.handle).await?;
    }
    if !active || wm.active_address().await?.as_deref() != Some(&route.window.address) {
        return Err(io::Error::other("focus verification failed"));
    }
    Ok((dispatched, received.elapsed().as_micros()))
}

struct Request {
    text: String,
    reply: oneshot::Sender<String>,
    received: Instant,
}

pub async fn serve(
    listener: UnixListener,
    mut views: watch::Receiver<Arc<LiveView>>,
    focused: watch::Sender<Option<ProcessKey>>,
    events: mpsc::WeakSender<crate::events::Event>,
    queries: mpsc::Sender<crate::ingest::Query>,
) {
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
    tokio::spawn(crate::wm::watch_layout(changed.clone()));
    tokio::spawn(async move {
        let mut last = None;
        let mut last_herdr = None;
        loop {
            let refreshed = refresh().await;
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
            if let Ok(map) = refreshed {
                let places: HashMap<i32, crate::events::Place> = map
                    .routes
                    .iter()
                    .filter_map(|(tty, route)| Some((*tty, route.place()?)))
                    .collect();
                maps_tx.send_replace(Arc::new(map));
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
    let mut samples = VecDeque::new();
    let mut failures = 0u64;
    let mut max_queue = 0;
    let mut attention_only = false;
    let mut last_completed = Instant::now();
    loop {
        tokio::select! {
            Ok(()) = maps_rx.changed() => {
                map = maps_rx.borrow_and_update().clone();
                if map.sampled > last_completed {
                    selected = map.focused.and_then(|tty| views.borrow().targets.iter().find(|t| t.tty == tty).map(|t| t.key));
                    focused.send_if_modified(|old| { let changed = *old != selected; *old = selected; changed });
                }
            },
            Some(req) = rx.recv() => {
                let view = views.borrow_and_update().clone();
                max_queue = max_queue.max(rx.len());
                if req.text == "metrics" {
                    let received = crate::collector::RECEIVED.load(std::sync::atomic::Ordering::Relaxed);
                    let dropped = crate::collector::DROPPED.load(std::sync::atomic::Ordering::Relaxed);
                    let malformed = crate::collector::MALFORMED.load(std::sync::atomic::Ordering::Relaxed);
                    let _ = req.reply.send(format!("{}\n", serde_json::json!({"samples": samples, "failures": failures,
                        "max_queue": max_queue, "route_count": map.routes.len(),
                        "routes": map.routes.iter().map(|(tty,r)| serde_json::json!({"tty": tty, "pane": r.wezterm_ids().map(|i| i.2), "window": r.wezterm_ids().map(|i| i.1), "address": r.window.address})).collect::<Vec<_>>(),
                        "received": received, "dropped": dropped, "malformed": malformed})));
                    continue;
                }
                if req.text.starts_with("pane-state ") {
                    let Some(state) = parse_pane_state(&req.text) else {
                        let _ = req.reply.send("error: usage: pane-state GUI WINDOW PANE true|false\n".into());
                        continue;
                    };
                    if let Some(tty) = pane_tty(&map.routes, &state) {
                        let key = views.borrow().targets.iter().find(|t| t.tty == tty).map(|t| t.key);
                        let current = selected.and_then(|k| views.borrow().targets.iter().find(|t| t.key == k).map(|t| t.tty));
                        let next = match (state.focused, key) {
                            (true, key) => Some(key),
                            (false, _) if current == Some(tty) => Some(None),
                            _ => None,
                        };
                        if let Some(next) = next {
                            selected = next;
                            last_completed = Instant::now();
                            focused.send_if_modified(|old| { let changed = *old != selected; *old = selected; changed });
                        }
                    }
                    let _ = req.reply.send("ok\n".into());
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
                if req.text == "bar" {
                    let attention = view.targets.iter().filter(|t| t.status == 3).count();
                    let working = view.targets.iter().filter(|t| t.status == 1).count();
                    let _ = req.reply.send(format!("{}\n", serde_json::json!({
                        "text": format!("{} agents · {} working · {} attention", view.targets.len(), working, attention),
                        "class": if attention > 0 { "attention" } else { "normal" },
                        "tooltip": view.targets.iter().map(|t| format!("{} · {}", t.title, t.project)).collect::<Vec<_>>().join("\n")
                    })));
                    continue;
                }
                let filtered;
                let candidates = if attention_only && matches!(req.text.as_str(), "next" | "prev" | "cycle") {
                    filtered = LiveView { version: view.version, generated_at: view.generated_at,
                        omitted: view.omitted,
                        targets: view.targets.iter().filter(|t| t.status == 3).cloned().collect() };
                    &filtered
                } else { &view };
                let Some(key) = choose(candidates, selected, &req.text) else {
                    let _ = req.reply.send("error: target unavailable or unknown command\n".into()); continue;
                };
                selected = Some(key);
                let tty = view.targets.iter().find(|t| t.key == key).unwrap().tty;
                let result = match map.routes.get(&tty).filter(|_| map.sampled.elapsed() < Duration::from_secs(5)) {
                    Some(route) => focus(key, tty, route, req.received).await,
                    None => Err(io::Error::other("terminal/window route unavailable")),
                };
                last_completed = Instant::now();
                let _ = req.reply.send(match result {
                    Ok((dispatch_us, verified_us)) => {
                        focused.send_if_modified(|old| { let changed = *old != Some(key); *old = Some(key); changed });
                        if samples.len() == 128 { samples.pop_front(); }
                        samples.push_back(serde_json::json!({"dispatch_us": dispatch_us, "verified_us": verified_us, "pid": key.pid}));
                        "ok\n".into()
                    },
                    Err(e) => { failures += 1; format!("error: {e}\n") }
                });
            }
        }
    }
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
