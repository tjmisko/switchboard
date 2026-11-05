use crate::{live::LiveView, process::ProcessKey, terminal};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    io,
    path::{Path, PathBuf},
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
    pub gui: Option<i64>,
    pub pane: u64,
    pub window: u64,
    pub address: String,
    pub socket: Option<PathBuf>,
    pub place: Option<crate::events::Place>,
}

pub fn join(panes: &Value, clients: &Value) -> HashMap<i32, Route> {
    join_for_gui(panes, clients, None, None)
}

pub fn join_for_gui(
    panes: &Value,
    clients: &Value,
    gui: Option<i64>,
    socket: Option<&Path>,
) -> HashMap<i32, Route> {
    let mut out = HashMap::new();
    let (Some(panes), Some(clients)) = (panes.as_array(), clients.as_array()) else {
        return out;
    };
    for pane in panes {
        let (Some(tty), Some(id), Some(window)) = (
            pane["tty_name"].as_str(),
            pane["pane_id"].as_u64(),
            pane["window_id"].as_u64(),
        ) else {
            continue;
        };
        let Some(tty) = terminal::tty_number(tty) else {
            continue;
        };
        let matches: Vec<_> = clients
            .iter()
            .filter(|c| {
                let Some(pid) = c["pid"].as_i64() else {
                    return false;
                };
                let marker = format!("[sbw:{pid}:{window}]");
                gui.is_none_or(|gui| pid == gui)
                    && c["mapped"] == true
                    && (c["title"].as_str().is_some_and(|s| s.ends_with(&marker))
                        || c["xdgTag"].as_str() == Some(marker.as_str()))
            })
            .collect();
        if matches.len() == 1
            && let Some(address) = matches[0]["address"].as_str()
        {
            let client = matches[0];
            let place = match (
                client["workspace"]["id"].as_i64(),
                client["at"][0].as_i64(),
                client["at"][1].as_i64(),
            ) {
                (Some(workspace), Some(x), Some(y)) if workspace != 0 => {
                    Some(crate::events::Place {
                        workspace,
                        x,
                        y,
                        tab: pane["tab_id"].as_u64().unwrap_or(0),
                        col: pane["left_col"].as_u64().unwrap_or(0),
                        row: pane["top_row"].as_u64().unwrap_or(0),
                    })
                }
                _ => None,
            };
            out.insert(
                tty,
                Route {
                    gui,
                    pane: id,
                    window,
                    address: address.into(),
                    socket: socket.map(Path::to_path_buf),
                    place,
                },
            );
        }
    }
    out
}

struct Map {
    sampled: Instant,
    routes: HashMap<i32, Route>,
    focused: Option<i32>,
}

async fn refresh() -> io::Result<Map> {
    let sampled = Instant::now();
    let clients = terminal::command("hyprctl", &["-j", "clients"]).await?;
    let clients: Value = serde_json::from_slice(&clients).map_err(io::Error::other)?;
    let base = std::env::var_os("WEZTERM_UNIX_SOCKET")
        .map(PathBuf::from)
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(|p| PathBuf::from(p).join("wezterm")));
    let mut tasks = tokio::task::JoinSet::new();
    let mut pids = std::collections::HashSet::new();
    for client in clients.as_array().into_iter().flatten() {
        if !client["class"]
            .as_str()
            .is_some_and(|s| s.to_lowercase().contains("wezterm"))
        {
            continue;
        }
        let Some(pid) = client["pid"].as_i64() else {
            continue;
        };
        if !pids.insert(pid) || pids.len() > 16 {
            continue;
        }
        let socket = base
            .as_ref()
            .map(|base| base.join(format!("gui-sock-{pid}")));
        tasks.spawn(async move {
            let (panes, clients) = tokio::join!(
                terminal::panes_for(socket.as_deref()),
                terminal::wezterm(socket.as_deref(), &["list-clients", "--format", "json"])
            );
            let focused_pane = clients
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|cs| {
                    cs.as_array()?
                        .iter()
                        .find(|c| c["pid"].as_i64() == Some(pid))?["focused_pane_id"]
                        .as_u64()
                });
            panes.map(|panes| (Some(pid), socket, panes, focused_pane))
        });
    }
    let mut maps = Vec::new();
    while let Some(result) = tasks.join_next().await {
        if let Ok(Ok(map)) = result {
            maps.push(map);
        }
    }
    if maps.is_empty() {
        maps.push((None, None, terminal::panes().await?, None));
    }
    tokio::task::spawn_blocking(move || {
        let mut routes = HashMap::new();
        let active = clients
            .as_array()
            .and_then(|cs| cs.iter().find(|c| c["focusHistoryID"] == 0))
            .and_then(|c| c["address"].as_str());
        let mut focused = None;
        for (gui, socket, panes, focused_pane) in maps {
            let joined = join_for_gui(&panes, &clients, gui, socket.as_deref());
            let selected = focused_tty(&joined, &panes, active, focused_pane);
            if selected.is_some() {
                focused = selected;
            }
            routes.extend(joined);
        }
        Map {
            sampled,
            routes,
            focused,
        }
    })
    .await
    .map_err(io::Error::other)
}

pub fn focused_tty(
    routes: &HashMap<i32, Route>,
    panes: &Value,
    active: Option<&str>,
    focused_pane: Option<u64>,
) -> Option<i32> {
    let mut candidates = routes.iter().filter(|(_, route)| {
        Some(route.address.as_str()) == active
            && match focused_pane {
                Some(pane) => route.pane == pane,
                None => panes.as_array().is_some_and(|ps| {
                    ps.iter()
                        .any(|p| p["pane_id"] == route.pane && p["is_active"] == true)
                }),
            }
    });
    let (tty, _) = candidates.next()?;
    candidates.next().is_none().then_some(*tty)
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
        route.gui == Some(state.gui) && route.window == state.window && route.pane == state.pane
    });
    let (tty, _) = matches.next()?;
    matches.next().is_none().then_some(*tty)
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
        "attention" => {
            return rows
                .iter()
                .find(|t| t.status == 3 && Some(t.key) != selected)
                .or_else(|| rows.iter().find(|t| t.status == 3))
                .map(|t| t.key);
        }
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
    terminal::wezterm(
        route.socket.as_deref(),
        &["activate-pane", "--pane-id", &route.pane.to_string()],
    )
    .await?;
    crate::wm::focus(&route.address).await?;
    let dispatched = received.elapsed().as_micros();
    let panes = terminal::panes_for(route.socket.as_deref()).await?;
    let active = panes.as_array().is_some_and(|ps| {
        ps.iter().any(|p| {
            p["pane_id"] == route.pane && p["window_id"] == route.window && p["is_active"] == true
        })
    });
    let window: Value =
        serde_json::from_slice(&terminal::command("hyprctl", &["-j", "activewindow"]).await?)
            .map_err(io::Error::other)?;
    if !active || window["address"].as_str() != Some(&route.address) {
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
) {
    let (tx, mut rx) = mpsc::channel::<Request>(256);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let tx = tx.clone();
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
    }));
    let changed = Arc::new(tokio::sync::Notify::new());
    tokio::spawn(crate::wm::watch_layout(changed.clone()));
    tokio::spawn(async move {
        let mut last = None;
        loop {
            if let Ok(map) = refresh().await {
                let places: HashMap<i32, crate::events::Place> = map
                    .routes
                    .iter()
                    .filter_map(|(tty, route)| Some((*tty, route.place?)))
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
                        "routes": map.routes.iter().map(|(tty,r)| serde_json::json!({"tty": tty, "pane": r.pane, "window": r.window, "address": r.address})).collect::<Vec<_>>(),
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
