//! Resolves focused window to an app and project.

use crate::model::events::{Event, EventKind, WindowContext};
use crate::model::live::LiveView;
use crate::terminal::Terminal;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

const CLASSES_VAR: &str = "SWITCHBOARD_TERMINAL_CLASSES";
const CACHE_TTL: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_secs(2);
const MAX_NODES: usize = 64;
const MAX_DEPTH: usize = 3;

pub struct Active {
    pub address: String,
    pub class: String,
    pub pid: i32,
}

enum Cwd {
    Found(PathBuf),
    Gone,
}

pub struct Resolver {
    proc_root: PathBuf,
    classes: Option<Vec<String>>,
    scanned: HashMap<(i32, i32), (Instant, PathBuf)>,
    address: Option<String>,
    last: Option<(String, Option<PathBuf>)>,
}

impl Resolver {
    pub fn new(proc_root: impl Into<PathBuf>, classes: Option<Vec<String>>) -> Resolver {
        Resolver {
            proc_root: proc_root.into(),
            classes,
            scanned: HashMap::new(),
            address: None,
            last: None,
        }
    }

    pub fn wants(&self, address: &str) -> bool {
        self.address.as_deref() != Some(address)
    }

    pub fn observe(
        &mut self,
        active: &Active,
        agents: &HashSet<i32>,
        now: Instant,
        project_of: &dyn Fn(&Path) -> Option<PathBuf>,
    ) -> Option<WindowContext> {
        if !self.wants(&active.address) || active.class.is_empty() {
            return None;
        }
        let terminal = match &self.classes {
            Some(classes) => classes.contains(&active.class),
            None => Terminal::ALL.iter().any(|t| t.owns_window(&active.class)),
        };
        let project = if terminal {
            match self.terminal_project(active.pid, agents, now, project_of) {
                Lookup::Agent => {
                    self.address = Some(active.address.clone());
                    self.last = None;
                    return None;
                }
                Lookup::Unresolved => return None,
                Lookup::Project(project) => project,
            }
        } else {
            None
        };
        self.address = Some(active.address.clone());
        let current = (active.class.clone(), project);
        if self.last.as_ref() == Some(&current) {
            return None;
        }
        self.last = Some(current.clone());
        Some(WindowContext {
            app: current.0,
            pid: active.pid,
            project: current.1,
        })
    }

    fn terminal_project(
        &mut self,
        pid: i32,
        agents: &HashSet<i32>,
        now: Instant,
        project_of: &dyn Fn(&Path) -> Option<PathBuf>,
    ) -> Lookup {
        if !self.proc_root.join(pid.to_string()).exists() {
            return Lookup::Unresolved;
        }
        let ptys = self.ptys(pid);
        let [(tty, tpgid)] = ptys.as_slice() else {
            return Lookup::Project(None);
        };
        if agents.contains(tty) {
            return Lookup::Agent;
        }
        if *tpgid <= 0 {
            return Lookup::Unresolved;
        }
        match self.foreground_cwd(pid, *tty, *tpgid, now) {
            Cwd::Found(cwd) => Lookup::Project(project_of(&cwd)),
            Cwd::Gone => Lookup::Unresolved,
        }
    }

    fn ptys(&self, pid: i32) -> Vec<(i32, i32)> {
        let mut found: Vec<(i32, i32)> = Vec::new();
        let mut queue = vec![(pid, 0)];
        let mut seen = 0;
        while let Some((parent, depth)) = queue.pop() {
            for child in self.children(parent) {
                seen += 1;
                if seen > MAX_NODES {
                    return found;
                }
                let Some(stat) = self.stat(child) else {
                    continue;
                };
                if stat.tty != 0 {
                    if !found.iter().any(|(tty, _)| *tty == stat.tty) {
                        found.push((stat.tty, stat.tpgid));
                    }
                    continue;
                }
                if depth + 1 < MAX_DEPTH {
                    queue.push((child, depth + 1));
                }
            }
        }
        found
    }

    fn children(&self, pid: i32) -> Vec<i32> {
        let tasks = self.proc_root.join(pid.to_string()).join("task");
        let Ok(entries) = std::fs::read_dir(tasks) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for entry in entries.flatten() {
            let Ok(text) = std::fs::read_to_string(entry.path().join("children")) else {
                continue;
            };
            out.extend(
                text.split_whitespace()
                    .filter_map(|p| p.parse::<i32>().ok()),
            );
        }
        out
    }

    fn stat(&self, pid: i32) -> Option<Stat> {
        let text =
            std::fs::read_to_string(self.proc_root.join(pid.to_string()).join("stat")).ok()?;
        parse_stat(&text)
    }

    fn foreground_cwd(&mut self, window: i32, tty: i32, tpgid: i32, now: Instant) -> Cwd {
        match std::fs::read_link(self.proc_root.join(tpgid.to_string()).join("cwd")) {
            Ok(cwd) => return Cwd::Found(cwd),
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Cwd::Gone,
            Err(_) => {}
        }
        self.scanned
            .retain(|_, (at, _)| now.saturating_duration_since(*at) < CACHE_TTL);
        if let Some((_, cwd)) = self.scanned.get(&(window, tpgid)) {
            return Cwd::Found(cwd.clone());
        }
        match self.scan_group(tty, tpgid) {
            Some(cwd) => {
                self.scanned.insert((window, tpgid), (now, cwd.clone()));
                Cwd::Found(cwd)
            }
            None => Cwd::Gone,
        }
    }

    fn scan_group(&self, tty: i32, pgrp: i32) -> Option<PathBuf> {
        let mut pids: Vec<i32> = std::fs::read_dir(&self.proc_root)
            .ok()?
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .collect();
        pids.sort_unstable();
        pids.into_iter()
            .filter(|pid| {
                self.stat(*pid)
                    .is_some_and(|s| s.tty == tty && s.pgrp == pgrp)
            })
            .find_map(|pid| {
                std::fs::read_link(self.proc_root.join(pid.to_string()).join("cwd")).ok()
            })
    }
}

enum Lookup {
    Agent,
    Unresolved,
    Project(Option<PathBuf>),
}

struct Stat {
    pgrp: i32,
    tty: i32,
    tpgid: i32,
}

fn parse_stat(text: &str) -> Option<Stat> {
    let rest = &text[text.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace().skip(2);
    let pgrp = fields.next()?.parse().ok()?;
    let tty = fields.nth(1)?.parse().ok()?;
    let tpgid = fields.next()?.parse().ok()?;
    Some(Stat { pgrp, tty, tpgid })
}

pub fn project_root(cwd: &Path) -> Option<PathBuf> {
    project_root_with(&crate::names::path(), cwd)
}

pub fn project_root_with(names: &Path, cwd: &Path) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    project_root_under(names, cwd, home.as_deref())
}

pub fn project_root_under(names: &Path, cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let real = cwd.canonicalize().ok()?;
    let listed = crate::names::root_in(names, cwd).or_else(|| crate::names::root_in(names, &real));
    if let Some(root) = listed {
        return Some(root.canonicalize().unwrap_or(root));
    }
    let home = home.and_then(|home| home.canonicalize().ok());
    real.ancestors()
        .filter(|dir| Some(*dir) != home.as_deref())
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

fn terminal_classes() -> Option<Vec<String>> {
    let list = std::env::var(CLASSES_VAR).ok()?;
    Some(
        list.split(',')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(String::from)
            .collect(),
    )
}

fn agent_ttys(live: &watch::Receiver<Arc<LiveView>>) -> HashSet<i32> {
    live.borrow()
        .targets
        .iter()
        .filter_map(|t| t.location?.tty())
        .collect()
}

fn parse_active(reply: &[u8]) -> Option<Active> {
    let window: serde_json::Value = serde_json::from_slice(reply).ok()?;
    Some(Active {
        address: window["address"].as_str()?.into(),
        class: window["class"].as_str()?.into(),
        pid: i32::try_from(window["pid"].as_i64()?).ok()?,
    })
}

pub async fn run(live: watch::Receiver<Arc<LiveView>>, events: mpsc::WeakSender<Event>) {
    run_with("/proc", live, events).await
}

pub async fn run_with(
    proc_root: impl Into<PathBuf>,
    live: watch::Receiver<Arc<LiveView>>,
    events: mpsc::WeakSender<Event>,
) {
    use tokio::io::AsyncBufReadExt;
    let resolver = Arc::new(Mutex::new(Resolver::new(proc_root, terminal_classes())));
    loop {
        if let Some(dir) = crate::wm::hyprland_instance()
            && let Ok(stream) = tokio::net::UnixStream::connect(dir.join(".socket2.sock")).await
        {
            // The event socket reports only changes, so read the window already focused.
            if !resolve_active(&resolver, &live, &events).await {
                return;
            }
            let mut lines = tokio::io::BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(("activewindowv2", payload)) = line.split_once(">>") else {
                    continue;
                };
                let wanted = crate::wm::event_address(payload).is_some_and(|address| {
                    resolver
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .wants(&address)
                });
                if !wanted {
                    continue;
                }
                if !resolve_active(&resolver, &live, &events).await {
                    return;
                }
            }
        }
        tokio::time::sleep(RETRY).await;
    }
}

async fn resolve_active(
    resolver: &Arc<Mutex<Resolver>>,
    live: &watch::Receiver<Arc<LiveView>>,
    events: &mpsc::WeakSender<Event>,
) -> bool {
    let Ok(reply) = crate::wm::hyprland_request("j/activewindow").await else {
        return true;
    };
    let Some(active) = parse_active(&reply) else {
        return true;
    };
    let agents = agent_ttys(live);
    let shared = resolver.clone();
    let observed = tokio::task::spawn_blocking(move || {
        let mut resolver = shared.lock().unwrap_or_else(|e| e.into_inner());
        resolver.observe(&active, &agents, Instant::now(), &project_root)
    })
    .await;
    let Ok(Some(context)) = observed else {
        return true;
    };
    let Some(events) = events.upgrade() else {
        return false;
    };
    events
        .send(Event::now(EventKind::Window(context)))
        .await
        .is_ok()
}
