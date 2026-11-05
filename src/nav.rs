use crate::{live::LiveView, process::ProcessKey, terminal};
use serde_json::Value;
use std::{collections::HashMap, io, path::Path, sync::Arc, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader}, net::{UnixListener, UnixStream}, sync::{mpsc, oneshot, watch}};

#[derive(Clone, Debug)]
pub struct Route {
    pub pane: u64,
    pub window: u64,
    pub address: String,
}

pub fn join(panes: &Value, clients: &Value) -> HashMap<i32, Route> {
    let mut out = HashMap::new();
    let (Some(panes), Some(clients)) = (panes.as_array(), clients.as_array()) else { return out; };
    for pane in panes {
        let (Some(tty), Some(id), Some(window)) = (pane["tty_name"].as_str(), pane["pane_id"].as_u64(), pane["window_id"].as_u64()) else { continue; };
        let Some(tty) = terminal::tty_number(tty) else { continue; };
        let matches: Vec<_> = clients.iter().filter(|c| {
            let Some(pid) = c["pid"].as_i64() else { return false; };
            let marker = format!("[sbw:{pid}:{window}]");
            c["mapped"] == true && (c["title"].as_str().is_some_and(|s| s.ends_with(&marker)) || c["xdgTag"].as_str() == Some(marker.as_str()))
        }).collect();
        if matches.len() == 1 {
            if let Some(address) = matches[0]["address"].as_str() {
                out.insert(tty, Route { pane: id, window, address: address.into() });
            }
        }
    }
    out
}

async fn refresh() -> io::Result<HashMap<i32, Route>> {
    let (panes, clients) = tokio::try_join!(terminal::panes(), terminal::command("hyprctl", &["-j", "clients"]))?;
    let clients = serde_json::from_slice(&clients).map_err(io::Error::other)?;
    tokio::task::spawn_blocking(move || join(&panes, &clients)).await.map_err(io::Error::other)
}

pub fn choose(view: &LiveView, selected: Option<ProcessKey>, command: &str) -> Option<ProcessKey> {
    let rows = &view.targets;
    if rows.is_empty() { return None; }
    let current = selected.and_then(|key| rows.iter().position(|t| t.key == key));
    let index = match command {
        "next" | "cycle" => current.map_or(0, |i| (i + 1) % rows.len()),
        "prev" => current.map_or(rows.len() - 1, |i| (i + rows.len() - 1) % rows.len()),
        _ => return command.strip_prefix("focus ").and_then(|id| rows.iter().find(|t| {
            id == format!("{}:{}", t.key.pid, t.key.starttime) || t.session.as_deref() == Some(id)
        })).map(|t| t.key),
    };
    Some(rows[index].key)
}

async fn focus(key: ProcessKey, route: &Route) -> io::Result<()> {
    let stat = procfs::process::Process::new(key.pid).and_then(|p| p.stat()).map_err(io::Error::other)?;
    if stat.starttime != key.starttime || key.boot != crate::process::boot_id() { return Err(io::Error::other("process lifetime ended")); }
    terminal::command("wezterm", &["cli", "--no-auto-start", "activate-pane", "--pane-id", &route.pane.to_string()]).await?;
    terminal::command("hyprctl", &["dispatch", "focuswindow", &format!("address:{}", route.address)]).await?;
    let panes = terminal::panes().await?;
    let active = panes.as_array().is_some_and(|ps| ps.iter().any(|p| p["pane_id"] == route.pane && p["window_id"] == route.window && p["is_active"] == true));
    let window: Value = serde_json::from_slice(&terminal::command("hyprctl", &["-j", "activewindow"]).await?).map_err(io::Error::other)?;
    if !active || window["address"].as_str() != Some(&route.address) { return Err(io::Error::other("focus verification failed")); }
    Ok(())
}

struct Request { text: String, reply: oneshot::Sender<String> }

pub async fn serve(listener: UnixListener, mut views: watch::Receiver<Arc<LiveView>>) {
    let (tx, mut rx) = mpsc::channel::<Request>(256);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else { return; };
            let tx = tx.clone();
            tokio::spawn(async move {
                let (reader, mut writer) = stream.into_split();
                let mut line = String::new();
                let mut reader = BufReader::new(reader.take(1024));
                if !matches!(tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line)).await, Ok(Ok(1..))) { return; }
                let (reply, response) = oneshot::channel();
                if tx.send(Request { text: line.trim().into(), reply }).await.is_err() { return; }
                if let Ok(result) = response.await { let _ = writer.write_all(result.as_bytes()).await; }
            });
        }
    });
    let (maps_tx, mut maps_rx) = watch::channel(Arc::new(HashMap::new()));
    tokio::spawn(async move {
        loop {
            if let Ok(map) = refresh().await { maps_tx.send_replace(Arc::new(map)); }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let mut map = maps_rx.borrow().clone();
    let mut view = views.borrow_and_update().clone();
    let mut selected = None;
    loop {
        tokio::select! {
            Ok(()) = views.changed() => { view = views.borrow_and_update().clone(); },
            Ok(()) = maps_rx.changed() => { map = maps_rx.borrow_and_update().clone(); },
            Some(req) = rx.recv() => {
                if req.text == "list" {
                    let _ = req.reply.send(format!("{}\n", view.json()));
                    continue;
                }
                let Some(key) = choose(&view, selected, &req.text) else {
                    let _ = req.reply.send("error: target unavailable or unknown command\n".into()); continue;
                };
                selected = Some(key);
                let tty = view.targets.iter().find(|t| t.key == key).unwrap().tty;
                if !map.contains_key(&tty) {
                    if let Ok(new) = refresh().await { map = Arc::new(new); }
                }
                let result = match map.get(&tty) {
                    Some(route) => focus(key, route).await,
                    None => Err(io::Error::other("terminal/window route unavailable")),
                };
                let _ = req.reply.send(match result { Ok(()) => "ok\n".into(), Err(e) => format!("error: {e}\n") });
            }
        }
    }
}

pub async fn client(path: &Path, command: &str) -> io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut stream = UnixStream::connect(path).await?;
    stream.write_all(format!("{command}\n").as_bytes()).await?;
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_string(&mut response)).await??;
    Ok(response)
}
