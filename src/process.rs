use crate::Harness;
use crate::harness::Custom;
use crate::events::{Event, EventKind};
use procfs::process::ProcState;
use rustix::process::{Pid, PidfdFlags, pidfd_open};
use std::collections::HashSet;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::unix::AsyncFd;
use tokio::sync::mpsc;

/// Passive snapshot of one process read during a /proc scan.
/// Just owns its data, no kernel handles or resources
#[derive(Debug, Clone)]
pub struct Process {
    pub pid: i32,
    pub ppid: i32,
    pub tty: i32,
    pub harness: Harness,
    pub cwd: Option<PathBuf>,
    pub state: ProcState,
    pub starttime: u64,
    pub boot: u128,
}

impl Process {
    pub fn process_key(&self) -> ProcessKey {
        ProcessKey {
            pid: self.pid,
            starttime: self.starttime,
            boot: self.boot,
        }
    }
}

/// Identity of one process lifetime. PID alone does not distinguish
/// a pid reused by a new process from one in continual use by the same
/// process. (pid, starttime) is a minimal id to resolve the difference.
#[derive(Hash, Eq, PartialEq, Clone, Copy, Debug)]
pub struct ProcessKey {
    pub pid: i32,
    pub starttime: u64,
    pub boot: u128,
}

pub const PROVIDER_PID: i32 = i32::MAX;
pub const PROVIDER_BOOT: u128 = u128::MAX;

impl ProcessKey {
    pub fn provided(&self) -> bool {
        self.boot == PROVIDER_BOOT
    }
}

pub fn boot_id() -> u128 {
    static BOOT: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *BOOT.get_or_init(|| {
        let value =
            std::fs::read_to_string("/proc/sys/kernel/random/boot_id").expect("read boot identity");
        u128::from_str_radix(&value.trim().replace('-', ""), 16).expect("parse boot identity")
    })
}

pub fn key_for_pid(pid: i32) -> Option<ProcessKey> {
    Some(ProcessKey {
        pid,
        starttime: read_starttime(pid)?,
        boot: boot_id(),
    })
}

pub fn snapshot(key: ProcessKey, customs: &[Custom]) -> Option<Process> {
    if key.boot != boot_id() {
        return None;
    }
    let p = procfs::process::Process::new(key.pid).ok()?;
    let stat = p.stat().ok()?;
    if stat.starttime != key.starttime || stat.tty_nr == 0 {
        return None;
    }
    let state = stat.state().ok()?;
    if matches!(state, ProcState::Dead | ProcState::Zombie) {
        return None;
    }
    Some(Process {
        pid: key.pid,
        starttime: key.starttime,
        boot: key.boot,
        ppid: stat.ppid,
        tty: stat.tty_nr,
        harness: Harness::from_comm(&stat.comm, customs)?.0,
        cwd: p.cwd().ok(),
        state,
    })
}

pub fn bind(
    source: crate::harness::Source,
    pid: i32,
    starttime: u64,
    cwd: Option<PathBuf>,
    customs: &[Custom],
) -> Option<Process> {
    if pid <= 0 || pid == PROVIDER_PID {
        return None;
    }
    let p = procfs::process::Process::new(pid).ok()?;
    let stat = p.stat().ok()?;
    if stat.starttime != starttime {
        return None;
    }
    let state = stat.state().ok()?;
    if matches!(state, ProcState::Dead | ProcState::Zombie) {
        return None;
    }
    if p.uid().ok()? != rustix::process::getuid().as_raw() {
        return None;
    }
    let tty = match Harness::from_comm(&stat.comm, customs) {
        Some((Harness::External(found), _)) if found == source => stat.tty_nr,
        Some(_) => return None,
        None => 0,
    };
    Some(Process {
        pid,
        ppid: stat.ppid,
        tty,
        harness: Harness::External(source),
        cwd: cwd.or_else(|| p.cwd().ok()),
        state,
        starttime,
        boot: boot_id(),
    })
}

pub fn definitely_dead(key: ProcessKey) -> bool {
    if key.boot != boot_id() {
        return true;
    }
    match procfs::process::Process::new(key.pid).and_then(|p| p.stat()) {
        Ok(stat) => {
            stat.starttime != key.starttime
                || matches!(stat.state(), Ok(ProcState::Dead | ProcState::Zombie))
        }
        Err(procfs::ProcError::NotFound(_)) => true,
        _ => false,
    }
}

pub const DAEMON: [&str; 3] = ["app-server", "--daemon", "--daemonize"];

pub fn interactive(harness: Harness, args: &[String]) -> bool {
    if args.iter().any(|arg| DAEMON.contains(&arg.as_str())) {
        return false;
    }
    let first = args
        .iter()
        .skip(1)
        .find(|arg| !arg.starts_with('-'))
        .map(String::as_str);
    match harness {
        Harness::Claude => {
            if args.iter().any(|arg| matches!(arg.as_str(), "-p" | "--print")) {
                return false;
            }
            !matches!(first, Some("mcp" | "doctor" | "update" | "install" | "daemon"))
        }
        Harness::Codex => !matches!(
            first,
            Some(
                "exec" | "review" | "login" | "logout" | "mcp" | "mcp-server" | "doctor"
                    | "app-server"
            )
        ),
        Harness::Pi => true,
        Harness::External(_) => false,
    }
}

/// Return a vector of harness-like processes.
/// - Depends on matching harness comm name.
///
/// # Note
///
/// Per-process races can be caused by a process exiting
/// between the directory listing and the stat read. If
/// the race condition is encountered, the processes is skipped.
pub fn scan_harnesses(customs: &[Custom]) -> Option<Vec<Process>> {
    let all = procfs::process::all_processes().ok()?;
    let mut out = Vec::new();
    for entry in all {
        let Ok(process) = entry else { continue };
        let Ok(stat) = process.stat() else { continue };
        let Some((harness, custom)) = Harness::from_comm(&stat.comm, customs) else {
            continue;
        };
        let Ok(state) = stat.state() else { continue };
        if matches!(state, ProcState::Zombie | ProcState::Dead) {
            continue;
        }
        if stat.tty_nr == 0 {
            continue;
        }
        if process
            .cmdline()
            .ok()
            .is_some_and(|args| match custom {
                Some(custom) => !custom.interactive(&args),
                None => !interactive(harness, &args),
            })
        {
            continue;
        }
        out.push(Process {
            pid: stat.pid,
            ppid: stat.ppid,
            tty: stat.tty_nr,
            harness,
            cwd: process.cwd().ok(),
            state,
            starttime: stat.starttime,
            boot: boot_id(),
        });
    }
    let keys: HashSet<_> = out.iter().map(|p| p.pid).collect();
    out.retain(|p| !keys.contains(&p.ppid));
    out.sort_by_key(|p| (p.starttime, p.pid));
    Some(out)
}

fn read_starttime(pid: i32) -> Option<u64> {
    procfs::process::Process::new(pid)
        .ok()?
        .stat()
        .ok()
        .map(|stat| stat.starttime)
}

/// Open a watch on the file using pidfd_open. When the pidfd
/// becomes readable, the process is no longer alive.
///
/// # References
/// - See `man 2 pidfd_open` for details.
fn open_watch(key: ProcessKey) -> Option<AsyncFd<OwnedFd>> {
    if key.boot != boot_id() {
        return None;
    }
    let pid = Pid::from_raw(key.pid)?;
    let fd = pidfd_open(pid, PidfdFlags::NONBLOCK).ok()?;
    // (starttime, pid) keys the process. Mismatch indicates
    // a new process has replaced the one we were watching on this pid
    if read_starttime(key.pid) != Some(key.starttime) {
        return None;
    }
    // Register with tokio reactor. Registration failures
    // remain outside of watched fds.
    AsyncFd::new(fd).ok()
}

async fn watch_death(key: ProcessKey, pidfd: AsyncFd<OwnedFd>, deaths: mpsc::Sender<ProcessKey>) {
    if pidfd.readable().await.is_ok() {
        let _ = deaths.send(key).await;
    }
}

pub fn suspended(state: ProcState) -> bool {
    state == ProcState::Stopped
}

pub fn suspensions(
    processes: &[Process],
    watched: &HashSet<ProcessKey>,
    stopped: &mut HashSet<ProcessKey>,
) -> Vec<(ProcessKey, bool)> {
    let mut changes = Vec::new();
    for p in processes {
        let key = p.process_key();
        if !watched.contains(&key) {
            continue;
        }
        let now = suspended(p.state);
        if now == stopped.contains(&key) {
            continue;
        }
        if now {
            stopped.insert(key);
        } else {
            stopped.remove(&key);
        }
        changes.push((key, now));
    }
    changes
}

pub async fn poll_processes(
    tx: mpsc::Sender<Event>,
    restored: Vec<(ProcessKey, bool)>,
    views: tokio::sync::watch::Receiver<std::sync::Arc<crate::live::LiveView>>,
    customs: &'static [Custom],
) {
    let (deaths_tx, mut deaths_rx) = mpsc::channel::<ProcessKey>(64);
    let mut watched: HashSet<ProcessKey> = restored.iter().map(|(key, _)| *key).collect();
    let mut stopped: HashSet<ProcessKey> = restored
        .into_iter()
        .filter_map(|(key, suspended)| suspended.then_some(key))
        .collect();
    for key in &watched {
        if let Some(pidfd) = open_watch(*key) {
            tokio::spawn(watch_death(*key, pidfd, deaths_tx.clone()));
        }
    }
    let mut tick = tokio::time::interval(Duration::from_millis(500));

    loop {
        tokio::select! {
            _ = tick.tick() => {
                let published = views.borrow().clone();
                for target in published.targets.iter().filter(|t| !t.key.provided()) {
                    if watched.insert(target.key) && let Some(pidfd) = open_watch(target.key) {
                        tokio::spawn(watch_death(target.key, pidfd, deaths_tx.clone()));
                    }
                }
                let keys: Vec<_> = watched.iter().copied().collect();
                let dead = tokio::task::spawn_blocking(move || keys.into_iter().filter(|key| definitely_dead(*key)).collect::<Vec<_>>()).await.unwrap_or_default();
                for key in dead {
                    watched.remove(&key);
                    stopped.remove(&key);
                    if tx.send(Event::now(EventKind::ProcessDeath(key))).await.is_err() { return; }
                }
                let Ok(Some(processes)) = tokio::task::spawn_blocking(move || scan_harnesses(customs)).await else { continue };
                for p in &processes {
                    let key = p.process_key();
                    if watched.contains(&key) {
                        continue;
                    }
                    let pidfd = open_watch(key);

                    // Insert before spawning: death event must not arrive before process entry.
                    watched.insert(key);
                    if let Some(pidfd) = pidfd { tokio::spawn(watch_death(key, pidfd, deaths_tx.clone())); }

                    if tx.send(Event::now(EventKind::ProcessDetect(p.clone()))).await.is_err() {
                        return;
                    }
                }
                for (key, suspended) in suspensions(&processes, &watched, &mut stopped) {
                    if tx.send(Event::now(EventKind::ProcessSuspend { key, suspended })).await.is_err() {
                        return;
                    }
                }
            }
            Some(key) = deaths_rx.recv() => {
                if !watched.remove(&key) { continue; }
                stopped.remove(&key);
                if tx.send(Event::now(EventKind::ProcessDeath(key))).await.is_err() {
                    return;
                }
            }
        }
    }
}
