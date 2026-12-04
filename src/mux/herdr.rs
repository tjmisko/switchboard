//! Herdr terminal multiplexer support.

use crate::{
    route::WindowHint,
    terminal::{OnFailure, Pane, PaneHandle, Spec, Terminal, tty_number},
};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    task::JoinSet,
};

pub(crate) const SPEC: Spec = Spec {
    name: "herdr",
    process: "herdr",
    window_classes: &[],
    on_failure: OnFailure::KeepLastGood,
    raises_own_window: false,
};

const CALL_TIMEOUT: Duration = Duration::from_millis(750);
const MAX_SERVERS: usize = 8;
const MAX_PANES: usize = 64;
const MAX_RESPONSE: u64 = 1 << 20;

pub const WORKING: u8 = 1;
pub const IDLE: u8 = 2;
pub const BLOCKED: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrPane {
    pub pane_id: String,
    pub terminal_id: String,
    pub tab: u64,
    pub focused: bool,
    pub agent: Option<String>,
    pub status: String,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SockState {
    Listen,
    Estab,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnixSocket {
    pub inode: u64,
    pub peer: u64,
    pub state: SockState,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HerdrProc {
    pub pid: i32,
    pub tty: i32,
    pub starttime: u64,
    pub sockets: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    pub pid: i32,
    pub api: PathBuf,
    pub host_tty: Option<i32>,
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub panes: Vec<Pane>,
    pub status: HashMap<i32, u8>,
}

pub fn parse_response(method: &str, line: &[u8]) -> io::Result<Value> {
    let response: Value = serde_json::from_slice(line).map_err(io::Error::other)?;
    if let Some(error) = response.get("error").filter(|e| !e.is_null()) {
        return Err(io::Error::other(format!(
            "herdr {method}: {}: {}",
            error["code"].as_str().unwrap_or("error"),
            error["message"].as_str().unwrap_or("")
        )));
    }
    match response.get("result") {
        Some(result) if !result.is_null() => Ok(result.clone()),
        _ => Err(io::Error::other(format!(
            "herdr {method}: response has no result"
        ))),
    }
}

pub async fn call(socket: &Path, method: &str, params: Value) -> io::Result<Value> {
    tokio::time::timeout(CALL_TIMEOUT, async {
        let mut stream = UnixStream::connect(socket).await?;
        let request = json!({"id": "switchboard", "method": method, "params": params});
        stream.write_all(format!("{request}\n").as_bytes()).await?;
        let mut line = String::new();
        BufReader::new(stream.take(MAX_RESPONSE))
            .read_line(&mut line)
            .await?;
        parse_response(method, line.as_bytes())
    })
    .await?
}

fn tab_number(tab_id: &str) -> u64 {
    let digits = tab_id.len() - tab_id.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    tab_id[tab_id.len() - digits..].parse().unwrap_or(0)
}

pub fn parse_panes(result: &Value) -> Vec<HerdrPane> {
    let mut out = Vec::new();
    for pane in result["panes"].as_array().into_iter().flatten() {
        let (Some(pane_id), Some(terminal_id)) =
            (pane["pane_id"].as_str(), pane["terminal_id"].as_str())
        else {
            continue;
        };
        if out.len() >= MAX_PANES {
            break;
        }
        out.push(HerdrPane {
            pane_id: pane_id.into(),
            terminal_id: terminal_id.into(),
            tab: tab_number(pane["tab_id"].as_str().unwrap_or("")),
            focused: pane["focused"] == true,
            agent: pane["agent"].as_str().map(String::from),
            status: pane["agent_status"].as_str().unwrap_or("unknown").into(),
            title: pane["terminal_title"]
                .as_str()
                .or(pane["title"].as_str())
                .unwrap_or("")
                .into(),
        });
    }
    out
}

pub fn authority(pane: &HerdrPane) -> Option<u8> {
    pane.agent.as_ref()?;
    match pane.status.as_str() {
        "working" => Some(WORKING),
        "blocked" => Some(BLOCKED),
        "idle" | "done" => Some(IDLE),
        _ => None,
    }
}

pub fn process_info_tty(result: &Value) -> Option<i32> {
    tty_from_info(result, tty_number)
}

pub fn tty_from_info(result: &Value, resolve: impl Fn(&str) -> Option<i32>) -> Option<i32> {
    let info = &result["process_info"];
    if let Some(tty) = info["tty"].as_str() {
        return tty.starts_with("/dev/pts/").then(|| resolve(tty)).flatten();
    }
    let pid = i32::try_from(info["shell_pid"].as_u64()?).ok()?;
    let stat = crate::sys::stat(pid).ok()??;
    (stat.tty != 0).then_some(stat.tty)
}

pub fn parse_ss(text: &str) -> Vec<UnixSocket> {
    let mut out = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [netid, state, _, _, local, local_inode, _, peer_inode] = words[..] else {
            continue;
        };
        let (Ok(inode), Ok(peer)) = (local_inode.parse(), peer_inode.parse()) else {
            continue;
        };
        if netid != "u_str" {
            continue;
        }
        out.push(UnixSocket {
            inode,
            peer,
            state: match state {
                "LISTEN" => SockState::Listen,
                "ESTAB" => SockState::Estab,
                _ => SockState::Other,
            },
            name: if local == "*" {
                "".into()
            } else {
                local.into()
            },
        });
    }
    out
}

pub fn client_socket_for(api: &Path) -> Option<PathBuf> {
    let stem = api.file_stem()?.to_str()?;
    Some(api.with_file_name(format!("{stem}-client.sock")))
}

pub fn topology(procs: &[HerdrProc], sockets: &[UnixSocket]) -> Vec<Server> {
    let mut holders: HashMap<u64, Vec<i32>> = HashMap::new();
    for proc in procs {
        for inode in &proc.sockets {
            holders.entry(*inode).or_default().push(proc.pid);
        }
    }
    let mut listening: HashMap<i32, Vec<&str>> = HashMap::new();
    for socket in sockets
        .iter()
        .filter(|s| s.state == SockState::Listen && !s.name.is_empty())
    {
        for pid in holders.get(&socket.inode).into_iter().flatten() {
            listening.entry(*pid).or_default().push(&socket.name);
        }
    }
    let mut servers = Vec::new();
    let mut by_client: HashMap<PathBuf, usize> = HashMap::new();
    for (pid, names) in &listening {
        for api in names {
            let api = PathBuf::from(api);
            let Some(client) = client_socket_for(&api) else {
                continue;
            };
            if client == api || !names.iter().any(|n| Path::new(n) == client) {
                continue;
            }
            by_client.insert(client, servers.len());
            servers.push(Server {
                pid: *pid,
                api,
                host_tty: None,
            });
        }
    }
    let mut best: HashMap<usize, (u64, i32, i32)> = HashMap::new();
    for socket in sockets
        .iter()
        .filter(|s| s.state == SockState::Estab && s.peer != 0)
    {
        let Some(&index) = by_client.get(Path::new(&socket.name)) else {
            continue;
        };
        for pid in holders.get(&socket.peer).into_iter().flatten() {
            let Some(proc) = procs.iter().find(|p| p.pid == *pid) else {
                continue;
            };
            if proc.pid == servers[index].pid || proc.tty == 0 {
                continue;
            }
            let rank = (proc.starttime, proc.pid, proc.tty);
            if best
                .get(&index)
                .is_none_or(|old| (old.0, old.1) < (rank.0, rank.1))
            {
                best.insert(index, rank);
            }
        }
    }
    for (index, (_, _, tty)) in best {
        servers[index].host_tty = Some(tty);
    }
    servers.sort_by(|a, b| a.api.cmp(&b.api));
    servers.truncate(MAX_SERVERS);
    servers
}

fn processes() -> Vec<HerdrProc> {
    use crate::sys;
    sys::recent(sys::RECENT)
        .iter()
        .filter(|stat| stat.comm == "herdr")
        .map(|stat| HerdrProc {
            pid: stat.pid,
            tty: stat.tty,
            starttime: stat.starttime,
            sockets: sys::linux::socket_inodes(stat.pid).into_iter().collect(),
        })
        .collect()
}

pub fn running() -> bool {
    crate::sys::recent(crate::sys::RECENT)
        .iter()
        .any(|stat| stat.comm == "herdr")
}

static TTYS: Mutex<Option<HashMap<(PathBuf, String), i32>>> = Mutex::new(None);

fn cached_tty(key: &(PathBuf, String)) -> Option<i32> {
    TTYS.lock().ok()?.as_ref()?.get(key).copied()
}

fn remember_tty(key: (PathBuf, String), tty: i32) {
    if let Ok(mut cache) = TTYS.lock() {
        cache.get_or_insert_with(HashMap::new).insert(key, tty);
    }
}

fn forget_ttys_except(seen: &HashSet<(PathBuf, String)>) {
    if let Ok(mut cache) = TTYS.lock()
        && let Some(cache) = cache.as_mut()
    {
        cache.retain(|key, _| seen.contains(key));
    }
}

async fn pane_tty(api: &Path, pane: &HerdrPane) -> Option<i32> {
    let key = (api.to_path_buf(), pane.terminal_id.clone());
    if let Some(tty) = cached_tty(&key) {
        return Some(tty);
    }
    let info = call(api, "pane.process_info", json!({"pane_id": pane.pane_id}))
        .await
        .ok()?;
    let tty = process_info_tty(&info)?;
    remember_tty(key, tty);
    Some(tty)
}

async fn server_panes(api: PathBuf) -> io::Result<Vec<(HerdrPane, i32)>> {
    let list = call(&api, "pane.list", json!({})).await?;
    let mut tasks = JoinSet::new();
    for pane in parse_panes(&list) {
        let api = api.clone();
        tasks.spawn(async move {
            let tty = pane_tty(&api, &pane).await?;
            Some((pane, tty))
        });
    }
    let mut out = Vec::new();
    while let Some(result) = tasks.join_next().await {
        if let Ok(Some(found)) = result {
            out.push(found);
        }
    }
    Ok(out)
}

pub fn build_scan(server: &Server, found: Vec<(HerdrPane, i32)>, scan: &mut Scan) {
    let mut claimed = HashSet::new();
    for (pane, tty) in found {
        if !claimed.insert(tty) {
            continue;
        }
        if let Some(status) = authority(&pane) {
            scan.status.insert(tty, status);
        }
        let Some(host) = server.host_tty else {
            continue;
        };
        scan.panes.push(Pane {
            tty,
            terminal: Terminal::Herdr,
            handle: PaneHandle::Herdr {
                socket: server.api.clone(),
                pane: pane.pane_id,
            },
            window: WindowHint::HostTty(host),
            focused: pane.focused,
            tab: pane.tab,
            col: 0,
            row: 0,
            title: pane.title,
        });
    }
}

type SocketCacheKey = Vec<(i32, u64, Vec<u64>)>;

// The socket table from `ss`, kept until the herdr processes or their sockets change.
static SOCKETS: Mutex<Option<(SocketCacheKey, Vec<UnixSocket>)>> = Mutex::new(None);

async fn sockets(procs: &[HerdrProc]) -> io::Result<Vec<UnixSocket>> {
    let mut key: Vec<_> = procs
        .iter()
        .map(|p| {
            let mut sockets = p.sockets.clone();
            sockets.sort_unstable();
            (p.pid, p.starttime, sockets)
        })
        .collect();
    key.sort();
    if let Some((held, table)) = SOCKETS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && *held == key
    {
        return Ok(table.clone());
    }
    let table = parse_ss(&String::from_utf8_lossy(
        &crate::terminal::command("ss", &["-xanH"]).await?,
    ));
    *SOCKETS.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, table.clone()));
    Ok(table)
}

pub async fn scan() -> io::Result<Scan> {
    let procs = tokio::task::spawn_blocking(processes)
        .await
        .map_err(io::Error::other)?;
    if procs.is_empty() {
        return Ok(Scan::default());
    }
    let servers = topology(&procs, &sockets(&procs).await?);
    let mut tasks = JoinSet::new();
    for server in servers {
        tasks.spawn(async move {
            let found = server_panes(server.api.clone()).await;
            (server, found)
        });
    }
    let mut scan = Scan::default();
    let mut seen = HashSet::new();
    let mut failed = false;
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok((server, Ok(found))) => {
                for (pane, _) in &found {
                    seen.insert((server.api.clone(), pane.terminal_id.clone()));
                }
                build_scan(&server, found, &mut scan);
            }
            _ => failed = true,
        }
    }
    if !failed {
        forget_ttys_except(&seen);
    }
    Ok(scan)
}

pub async fn focus(socket: &Path, pane: &str) -> io::Result<()> {
    call(socket, "pane.focus", json!({"pane_id": pane})).await?;
    Ok(())
}

pub async fn is_focused(socket: &Path, pane: &str) -> io::Result<bool> {
    let list = call(socket, "pane.list", json!({})).await?;
    Ok(parse_panes(&list)
        .iter()
        .any(|p| p.pane_id == pane && p.focused))
}
