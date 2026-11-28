use crate::Harness;
use crate::harness::Custom;
use crate::model::events::{Descendant, Event, EventKind, TreeDiff};
use crate::model::status::Status;
use crate::model::tasks::ProcessOrigin;
use crate::sys::{self, ProcState};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;

/// Passive snapshot of one process read during a process scan.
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
    pub parent: Option<ProcessKey>,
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

pub use crate::sys::boot_id;

pub fn key_for_pid(pid: i32) -> Option<ProcessKey> {
    Some(ProcessKey {
        pid,
        starttime: read_starttime(pid)?,
        boot: boot_id(),
    })
}

pub fn snapshot(key: ProcessKey, customs: &[Custom]) -> Option<Process> {
    snapshot_using(key, customs, |pid| sys::stat(pid).ok().flatten(), sys::cmdline)
}

pub fn snapshot_using(
    key: ProcessKey,
    customs: &[Custom],
    stat_of: impl Fn(i32) -> Option<sys::Stat>,
    cmdline: impl Fn(i32) -> Option<Vec<String>>,
) -> Option<Process> {
    if key.boot != boot_id() {
        return None;
    }
    let stat = stat_of(key.pid)?;
    if stat.starttime != key.starttime {
        return None;
    }
    if matches!(stat.state, ProcState::Dead | ProcState::Zombie) {
        return None;
    }
    let found = identify(key.pid, &stat.comm, customs)?;
    let parent = outer_harness(&stat, customs, &stat_of);
    if stat.tty == 0 {
        let skip = found.args.or_else(|| cmdline(key.pid)).is_some_and(|args| match found.custom {
            Some(custom) => !custom.interactive(&args),
            None => !interactive(found.harness, &args),
        });
        if skip {
            return None;
        }
        parent?;
    }
    Some(Process {
        pid: key.pid,
        starttime: key.starttime,
        boot: key.boot,
        ppid: stat.ppid,
        tty: stat.tty,
        harness: found.harness,
        cwd: sys::cwd(key.pid),
        state: stat.state,
        parent,
    })
}

fn outer_harness(stat: &sys::Stat, customs: &[Custom], stat_of: &impl Fn(i32) -> Option<sys::Stat>) -> Option<ProcessKey> {
    let mut pid = stat.ppid;
    for _ in 0..ANCESTOR_DEPTH {
        if pid <= 1 {
            return None;
        }
        let ancestor = stat_of(pid)?;
        if !matches!(ancestor.state, ProcState::Dead | ProcState::Zombie)
            && identify(pid, &ancestor.comm, customs).is_some()
        {
            return Some(ProcessKey { pid, starttime: ancestor.starttime, boot: boot_id() });
        }
        pid = ancestor.ppid;
    }
    None
}

pub fn bind(
    source: crate::harness::Source,
    pid: i32,
    starttime: u64,
    cwd: Option<PathBuf>,
    customs: &[Custom],
) -> Option<Process> {
    if pid <= 0 {
        return None;
    }
    let stat = sys::stat(pid).ok()??;
    if stat.starttime != starttime {
        return None;
    }
    let state = stat.state;
    if matches!(state, ProcState::Dead | ProcState::Zombie) {
        return None;
    }
    if sys::uid(pid)? != rustix::process::getuid().as_raw() {
        return None;
    }
    let tty = match Harness::from_comm(&stat.comm, customs) {
        Some((Harness::External(found), _)) if found == source => stat.tty,
        Some(_) => return None,
        None => 0,
    };
    Some(Process {
        pid,
        ppid: stat.ppid,
        tty,
        harness: Harness::External(source),
        cwd: cwd.or_else(|| sys::cwd(pid)),
        state,
        starttime,
        boot: boot_id(),
        parent: None,
    })
}

pub fn definitely_dead(key: ProcessKey) -> bool {
    if key.boot != boot_id() {
        return true;
    }
    match sys::stat(key.pid) {
        Ok(Some(stat)) => {
            stat.starttime != key.starttime
                || matches!(stat.state, ProcState::Dead | ProcState::Zombie)
        }
        Ok(None) => true,
        Err(_) => false,
    }
}

/// A harness and how it was told apart.
pub struct Identified<'a> {
    pub harness: Harness,
    /// The custom definition that matched, when one did.
    pub custom: Option<&'a Custom>,
    /// The command line, when `argv[0]` had to be read to decide.
    pub args: Option<Vec<String>>,
}

/// Harness for a process, by `comm` first (built-in or a configured custom), then by
/// the basename of `argv[0]`, for built-ins whose comm is not their name. Returns the
/// command line when it had to be read, so callers need not read it twice.
pub fn identify<'a>(pid: i32, comm: &str, customs: &'a [Custom]) -> Option<Identified<'a>> {
    if let Some((harness, custom)) = Harness::from_comm(comm, customs) {
        return Some(Identified { harness, custom, args: None });
    }
    let args = sys::cmdline(pid)?;
    Some(Identified { harness: Harness::from_argv0(&args)?, custom: None, args: Some(args) })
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
            args.iter().any(|arg| matches!(arg.as_str(), "-p" | "--print"))
                || !matches!(first, Some("mcp" | "doctor" | "update" | "install" | "daemon"))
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
/// - Depends on matching the harness name in comm, or in `argv[0]`.
///
/// # Note
///
/// Per-process races can be caused by a process exiting
/// between the directory listing and the stat read. If
/// the race condition is encountered, the processes is skipped.
pub fn scan_harnesses(customs: &[Custom]) -> Option<Vec<Process>> {
    scan_stats(&sys::processes(), customs)
}

fn scan_stats(stats: &[sys::Stat], customs: &[Custom]) -> Option<Vec<Process>> {
    let mut cache = VERDICTS.lock().unwrap_or_else(|e| e.into_inner());
    scan_harnesses_in(stats, customs, sys::cmdline, &mut cache)
}

// Verdicts for ttyed processes, keyed by pid, starttime and comm, so an exec is seen again.
pub type Verdicts = (usize, HashMap<(i32, u64, String), Option<Harness>>);

static VERDICTS: std::sync::LazyLock<std::sync::Mutex<Verdicts>> = std::sync::LazyLock::new(Default::default);

const ANCESTOR_DEPTH: usize = 64;

fn nearest_harness(stat: &sys::Stat, by_pid: &HashMap<i32, &sys::Stat>, harnesses: &HashSet<i32>) -> Option<i32> {
    let mut pid = stat.ppid;
    for _ in 0..ANCESTOR_DEPTH {
        if harnesses.contains(&pid) {
            return Some(pid);
        }
        pid = by_pid.get(&pid)?.ppid;
    }
    None
}

pub fn scan_harnesses_in(
    stats: &[sys::Stat],
    customs: &[Custom],
    cmdline: impl Fn(i32) -> Option<Vec<String>>,
    cache: &mut Verdicts,
) -> Option<Vec<Process>> {
    let mut out = Vec::new();
    let (owner, verdicts) = cache;
    if *owner != customs.as_ptr() as usize {
        *owner = customs.as_ptr() as usize;
        verdicts.clear();
    }
    let mut kept = HashMap::with_capacity(verdicts.len());
    let by_pid: HashMap<i32, &sys::Stat> = stats.iter().map(|s| (s.pid, s)).collect();
    let mut found: HashSet<i32> = HashSet::new();
    let mut judge = |stat: &sys::Stat| -> Option<Process> {
        let pid = stat.pid;
        let key = (pid, stat.starttime, stat.comm.clone());
        let verdict = match verdicts.remove(&key) {
            Some(verdict) => verdict,
            None => identify(pid, &stat.comm, customs).and_then(|Identified { harness, custom, args }| {
                let skip = args.or_else(|| cmdline(pid)).is_some_and(|args| match custom {
                    Some(custom) => !custom.interactive(&args),
                    None => !interactive(harness, &args),
                });
                (!skip).then_some(harness)
            }),
        };
        kept.insert(key, verdict);
        Some(Process {
            pid: stat.pid,
            ppid: stat.ppid,
            tty: stat.tty,
            harness: verdict?,
            cwd: sys::cwd(pid),
            state: stat.state,
            starttime: stat.starttime,
            boot: boot_id(),
            parent: None,
        })
    };
    let live = |stat: &&sys::Stat| !matches!(stat.state, ProcState::Zombie | ProcState::Dead);
    for stat in stats.iter().filter(live).filter(|stat| stat.tty != 0) {
        if let Some(process) = judge(stat) {
            found.insert(process.pid);
            out.push(process);
        }
    }
    let mut loose: Vec<&sys::Stat> = stats.iter().filter(live).filter(|stat| stat.tty == 0).collect();
    loose.sort_by_key(|stat| (stat.starttime, stat.pid));
    for stat in loose {
        if nearest_harness(stat, &by_pid, &found).is_none() {
            continue;
        }
        if let Some(process) = judge(stat) {
            found.insert(process.pid);
            out.push(process);
        }
    }
    *verdicts = kept;
    out.retain(|p| !found.contains(&p.ppid));
    let kept: HashSet<i32> = out.iter().map(|p| p.pid).collect();
    for p in &mut out {
        let Some(stat) = by_pid.get(&p.pid) else { continue };
        p.parent = nearest_harness(stat, &by_pid, &kept).map(|pid| ProcessKey {
            pid,
            starttime: by_pid[&pid].starttime,
            boot: p.boot,
        });
    }
    out.sort_by_key(|p| (p.starttime, p.pid));
    Some(out)
}

const SHELLS: [&str; 6] = ["bash", "sh", "zsh", "dash", "fish", "ksh"];

pub fn is_shell(comm: &str) -> bool {
    SHELLS.contains(&comm)
}

pub fn shell_parents(stats: &[sys::Stat], shell: impl Fn(&sys::Stat) -> bool) -> HashSet<i32> {
    stats
        .iter()
        .filter(|s| !matches!(s.state, ProcState::Zombie | ProcState::Dead) && shell(s))
        .map(|s| s.ppid)
        .collect()
}

pub fn shell_command(args: &[String]) -> Option<String> {
    let at = args.iter().position(|arg| arg == "-c")?;
    let script = args.get(at + 1)?;
    let Some((_, rest)) = script.split_once("eval ") else {
        return Some(script.clone());
    };
    Some(shell_word(rest))
}

fn shell_word(text: &str) -> String {
    let mut word = String::new();
    let mut chars = text.trim_start().chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => break,
            '\'' => word.extend(chars.by_ref().take_while(|c| *c != '\'')),
            '"' => {
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => word.extend(chars.next()),
                        c => word.push(c),
                    }
                }
            }
            '\\' => word.extend(chars.next()),
            c => word.push(c),
        }
    }
    word
}

pub fn serving(pid: i32) -> bool {
    sys::cmdline(pid).and_then(|args| shell_command(&args)).is_some_and(|command| crate::transcript::server(&command))
}

pub fn shells_gone(
    targets: &[crate::model::live::Target],
    parents: &HashSet<i32>,
    sent: &mut HashMap<ProcessKey, i64>,
) -> Vec<ProcessKey> {
    let mut gone = Vec::new();
    let mut waiting = HashSet::new();
    for target in targets {
        let Some(key) = target.key.process() else {
            continue;
        };
        if target.harness != Harness::Claude || target.status != Status::Delegating {
            continue;
        }
        waiting.insert(key);
        if parents.contains(&key.pid) {
            sent.remove(&key);
            continue;
        }
        if sent.insert(key, target.status_since) == Some(target.status_since) {
            continue;
        }
        gone.push(key);
    }
    sent.retain(|key, _| waiting.contains(key));
    gone
}

const LISTEN_RECHECK_MS: i64 = 10_000;
const LISTEN_SLOW_MS: i64 = 5_000;

#[derive(Default)]
pub struct Trees {
    harnesses: HashMap<ProcessKey, Tree>,
}

#[derive(Default)]
struct Tree {
    observed: bool,
    argv: Option<Vec<String>>,
    seen: HashMap<ProcessKey, Seen>,
    deferred: HashSet<ProcessKey>,
}

struct Seen {
    origin: ProcessOrigin,
    listening: bool,
    recheck_until: i64,
    checked: i64,
}

struct Walked {
    harness: ProcessKey,
    started: Vec<Descendant>,
    ended: Vec<ProcessKey>,
    recheck: Vec<ProcessKey>,
}

impl Trees {
    #[allow(clippy::too_many_arguments)]
    pub fn observe(
        &mut self,
        harnesses: &[Process],
        stats: &[sys::Stat],
        boot: u128,
        cmdline: impl Fn(i32) -> Option<Vec<String>>,
        listening: impl Fn(&[i32]) -> HashSet<i32>,
        started: impl Fn(u64) -> Option<i64>,
        now: i64,
    ) -> Vec<TreeDiff> {
        let present: HashSet<ProcessKey> = harnesses.iter().map(Process::process_key).collect();
        self.harnesses.retain(|key, _| present.contains(key));
        let live: Vec<&sys::Stat> =
            stats.iter().filter(|s| !matches!(s.state, ProcState::Zombie | ProcState::Dead)).collect();
        let by_pid: HashMap<i32, &sys::Stat> = live.iter().map(|s| (s.pid, *s)).collect();
        let mut children: HashMap<i32, Vec<&sys::Stat>> = HashMap::new();
        for stat in &live {
            children.entry(stat.ppid).or_default().push(stat);
        }
        let mut walked = Vec::new();
        for harness in harnesses {
            let key = harness.process_key();
            let tree = self.harnesses.entry(key).or_default();
            if !tree.observed && tree.argv.is_none() {
                tree.argv = cmdline(harness.pid);
            }
            walked.push(tree.walk(harness, &present, &by_pid, &children, boot, &cmdline, &started, now));
        }
        let mut asked: Vec<i32> = Vec::new();
        for walk in &walked {
            asked.extend(walk.started.iter().map(|d| d.key.pid));
            asked.extend(walk.recheck.iter().map(|key| key.pid));
        }
        let bound = if asked.is_empty() { HashSet::new() } else { listening(&asked) };
        let mut diffs = Vec::new();
        for mut walk in walked {
            let Some(tree) = self.harnesses.get_mut(&walk.harness) else {
                continue;
            };
            for descendant in &mut walk.started {
                descendant.listening = bound.contains(&descendant.key.pid);
                tree.seen.insert(
                    descendant.key,
                    Seen {
                        origin: descendant.origin,
                        listening: descendant.listening,
                        recheck_until: descendant.start.saturating_add(LISTEN_RECHECK_MS),
                        checked: now,
                    },
                );
            }
            let mut now_listening = Vec::new();
            for key in walk.recheck {
                let listens = bound.contains(&key.pid);
                if let Some(seen) = tree.seen.get_mut(&key) {
                    seen.checked = now;
                    seen.listening = listens;
                }
                if listens {
                    now_listening.push(key);
                }
            }
            let full = !tree.observed;
            tree.observed = true;
            if !full && walk.started.is_empty() && walk.ended.is_empty() && now_listening.is_empty() {
                continue;
            }
            chunk(&mut diffs, walk.harness, full, walk.started, walk.ended, now_listening);
        }
        diffs
    }
}

impl Tree {
    #[allow(clippy::too_many_arguments)]
    fn walk(
        &mut self,
        harness: &Process,
        harnesses: &HashSet<ProcessKey>,
        by_pid: &HashMap<i32, &sys::Stat>,
        children: &HashMap<i32, Vec<&sys::Stat>>,
        boot: u128,
        cmdline: &impl Fn(i32) -> Option<Vec<String>>,
        started: &impl Fn(u64) -> Option<i64>,
        now: i64,
    ) -> Walked {
        let key_of = |stat: &sys::Stat| ProcessKey { pid: stat.pid, starttime: stat.starttime, boot };
        let mut stack: Vec<(&sys::Stat, Option<ProcessOrigin>)> = Vec::new();
        for key in self.seen.keys() {
            if let Some(stat) = by_pid.get(&key.pid).filter(|stat| key_of(stat) == *key) {
                stack.push((stat, None));
            }
        }
        for stat in children.get(&harness.pid).into_iter().flatten() {
            stack.push((stat, None));
        }
        let mut visited: HashSet<i32> = HashSet::from([harness.pid]);
        let mut present: HashSet<ProcessKey> = HashSet::new();
        let mut fresh = Vec::new();
        let mut deferred = HashSet::new();
        while let Some((stat, parent)) = stack.pop() {
            if !visited.insert(stat.pid) {
                continue;
            }
            let key = key_of(stat);
            if harnesses.contains(&key) {
                continue;
            }
            let origin = if let Some(seen) = self.seen.get(&key) {
                present.insert(key);
                seen.origin
            } else {
                let args = cmdline(stat.pid);
                let stale = parent.is_none()
                    && harness.harness.has_tool_runner()
                    && args.as_ref().and_then(|args| args.first()).is_some_and(|arg0| !named(arg0, &stat.comm));
                if !self.deferred.contains(&key) && args.is_some() && (args == self.argv || stale) {
                    deferred.insert(key);
                    continue;
                }
                let args = args.unwrap_or_default();
                let (origin, command) = origin_of(harness.harness, parent, &stat.comm, &args);
                fresh.push(Descendant {
                    key,
                    ppid: stat.ppid,
                    start: started(stat.starttime).unwrap_or(now),
                    command,
                    origin,
                    listening: false,
                });
                origin
            };
            for child in children.get(&stat.pid).into_iter().flatten() {
                stack.push((child, Some(origin)));
            }
        }
        self.deferred = deferred;
        let ended: Vec<ProcessKey> = self.seen.keys().filter(|key| !present.contains(key)).copied().collect();
        for key in &ended {
            self.seen.remove(key);
        }
        let recheck = self
            .seen
            .iter()
            .filter(|(_, seen)| {
                !seen.listening
                    && (now < seen.recheck_until
                        || (seen.origin != ProcessOrigin::Direct && now >= seen.checked.saturating_add(LISTEN_SLOW_MS)))
            })
            .map(|(key, _)| *key)
            .collect();
        fresh.sort_by_key(|d| (d.start, d.key.pid));
        Walked { harness: harness.process_key(), started: fresh, ended, recheck }
    }
}

fn named(arg0: &str, comm: &str) -> bool {
    let name = arg0.rsplit('/').next().unwrap_or(arg0).as_bytes();
    name.get(..15).unwrap_or(name) == comm.as_bytes()
}

fn origin_of(harness: Harness, parent: Option<ProcessOrigin>, comm: &str, args: &[String]) -> (ProcessOrigin, Option<String>) {
    let joined = Some(crate::transcript::task_command(&args.join(" "))).filter(|command| !command.is_empty());
    match parent {
        Some(ProcessOrigin::Runner | ProcessOrigin::Tool) => (ProcessOrigin::Tool, joined),
        Some(origin) => (origin, joined),
        None if !harness.has_tool_runner() => (ProcessOrigin::Unknown, joined),
        None => match harness.tool_runner(comm, args) {
            Some(command) => (ProcessOrigin::Runner, Some(crate::transcript::task_command(&command))),
            None => (ProcessOrigin::Direct, joined),
        },
    }
}

fn chunk(
    diffs: &mut Vec<TreeDiff>,
    harness: ProcessKey,
    full: bool,
    started: Vec<Descendant>,
    ended: Vec<ProcessKey>,
    listening: Vec<ProcessKey>,
) {
    use crate::wire::TREE_CHUNK;
    let count = [started.len(), ended.len(), listening.len()].into_iter().map(|n| n.div_ceil(TREE_CHUNK)).max().unwrap_or(0).max(1);
    let mut started = started.into_iter();
    let mut ended = ended.into_iter();
    let mut listening = listening.into_iter();
    for index in 0..count {
        diffs.push(TreeDiff {
            harness,
            full,
            more: index + 1 < count,
            started: started.by_ref().take(TREE_CHUNK).collect(),
            ended: ended.by_ref().take(TREE_CHUNK).collect(),
            listening: listening.by_ref().take(TREE_CHUNK).collect(),
        });
    }
}

fn read_starttime(pid: i32) -> Option<u64> {
    sys::stat(pid).ok()?.map(|stat| stat.starttime)
}

/// Open a watch on the process. When it becomes readable,
/// the process is no longer alive. See `sys::watch_exit`.
pub fn open_watch(key: ProcessKey) -> Option<sys::ExitWatch> {
    if key.boot != boot_id() {
        return None;
    }
    sys::watch_exit(key.pid, key.starttime)
}

async fn watch_death(key: ProcessKey, pidfd: sys::ExitWatch, deaths: mpsc::Sender<ProcessKey>) {
    if pidfd.readable().await.is_ok() {
        let _ = deaths.send(key).await;
    }
}

pub fn watchable(targets: &[crate::model::live::Target]) -> Vec<ProcessKey> {
    targets.iter().filter_map(|t| t.key.process()).collect()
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

// The all-keys death sweep runs every this many ticks, as a safety net for the pidfd watchers.
const SWEEP_TICKS: u64 = 15;

const POLL: Duration = Duration::from_secs(2);

// Wait for the next tick, or for a hook from a process not yet watched. False when
// the hint was for a known process.
async fn poll_wake(
    tick: &mut tokio::time::Interval,
    hints: &mut mpsc::Receiver<ProcessKey>,
    watched: &HashSet<ProcessKey>,
) -> bool {
    tokio::select! {
        _ = tick.tick() => true,
        Some(key) = hints.recv() => {
            if watched.contains(&key) {
                return false;
            }
            crate::counters::add(&crate::counters::POLL_HINTS, 1);
            tick.reset();
            true
        }
    }
}

pub async fn poll_processes(
    tx: mpsc::Sender<Event>,
    restored: Vec<(ProcessKey, bool)>,
    views: tokio::sync::watch::Receiver<std::sync::Arc<crate::model::live::LiveView>>,
    customs: &'static [Custom],
    mut hints: mpsc::Receiver<ProcessKey>,
) {
    let (deaths_tx, mut deaths_rx) = mpsc::channel::<ProcessKey>(64);
    let mut watched: HashSet<ProcessKey> = restored.iter().map(|(key, _)| *key).collect();
    let mut stopped: HashSet<ProcessKey> = restored
        .into_iter()
        .filter_map(|(key, suspended)| suspended.then_some(key))
        .collect();
    // Watched keys with no pidfd. Only these are checked every tick.
    let mut blind: HashSet<ProcessKey> = HashSet::new();
    for key in &watched {
        match open_watch(*key) {
            Some(pidfd) => { tokio::spawn(watch_death(*key, pidfd, deaths_tx.clone())); }
            None => { blind.insert(*key); }
        }
    }
    let mut shells_sent: HashMap<ProcessKey, i64> = HashMap::new();
    let mut trees = Trees::default();
    let mut tick = tokio::time::interval(POLL);
    let mut ticks: u64 = 0;

    loop {
        tokio::select! {
            woke = poll_wake(&mut tick, &mut hints, &watched) => {
                if !woke { continue; }
                crate::counters::add(&crate::counters::POLL_TICKS, 1);
                ticks += 1;
                let published = views.borrow().clone();
                for key in watchable(&published.targets) {
                    if watched.insert(key) {
                        match open_watch(key) {
                            Some(pidfd) => { tokio::spawn(watch_death(key, pidfd, deaths_tx.clone())); }
                            None => { blind.insert(key); }
                        }
                    }
                }
                let keys: Vec<_> = if ticks.is_multiple_of(SWEEP_TICKS) {
                    watched.iter().copied().collect()
                } else {
                    blind.iter().copied().collect()
                };
                crate::counters::add(&crate::counters::DEAD_CHECKS, keys.len() as u64);
                let dead = tokio::task::spawn_blocking(move || keys.into_iter().filter(|key| definitely_dead(*key)).collect::<Vec<_>>()).await.unwrap_or_default();
                crate::counters::add(&crate::counters::DEAD_FOUND, dead.len() as u64);
                for key in dead {
                    watched.remove(&key);
                    blind.remove(&key);
                    stopped.remove(&key);
                    if tx.send(Event::now(EventKind::ProcessDeath(key))).await.is_err() { return; }
                }
                let delegating: HashSet<i32> = published
                    .targets
                    .iter()
                    .filter(|t| t.harness == Harness::Claude && t.status == Status::Delegating)
                    .filter_map(|t| t.key.process().map(|key| key.pid))
                    .collect();
                let mut taken = std::mem::take(&mut trees);
                let Ok((scanned, parents, returned, diffs)) = tokio::task::spawn_blocking(move || {
                    let stats = sys::processes();
                    let parents = shell_parents(&stats, |s| is_shell(&s.comm) && !(delegating.contains(&s.ppid) && serving(s.pid)));
                    let scanned = scan_stats(&stats, customs);
                    let now = chrono::Utc::now().timestamp_millis();
                    let diffs = scanned
                        .as_deref()
                        .map(|harnesses| taken.observe(harnesses, &stats, boot_id(), sys::cmdline, sys::listening, sys::started_ms, now))
                        .unwrap_or_default();
                    (scanned, parents, taken, diffs)
                }).await else { continue };
                trees = returned;
                let Some(processes) = scanned else { continue };
                for key in shells_gone(&published.targets, &parents, &mut shells_sent) {
                    if tx.send(Event::now(EventKind::ShellsGone(key))).await.is_err() {
                        return;
                    }
                }
                for p in &processes {
                    let key = p.process_key();
                    if watched.contains(&key) {
                        continue;
                    }
                    let pidfd = open_watch(key);

                    // Insert before spawning: death event must not arrive before process entry.
                    watched.insert(key);
                    match pidfd {
                        Some(pidfd) => { tokio::spawn(watch_death(key, pidfd, deaths_tx.clone())); }
                        None => { blind.insert(key); }
                    }

                    if tx.send(Event::now(EventKind::ProcessDetect(p.clone()))).await.is_err() {
                        return;
                    }
                }
                for diff in diffs {
                    if tx.send(Event::now(EventKind::ProcessTreeObserved(diff))).await.is_err() {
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
                crate::counters::add(&crate::counters::PIDFD_DEATHS, 1);
                if !watched.remove(&key) { continue; }
                blind.remove(&key);
                stopped.remove(&key);
                if tx.send(Event::now(EventKind::ProcessDeath(key))).await.is_err() {
                    return;
                }
            }
        }
    }
}
