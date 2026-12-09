// KDE Plasma on Wayland, through KWin scripts loaded over D-Bus with `busctl`.

use super::{Window, session::session_var};
use serde_json::{Value, json};
use std::{
    io,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};

const SCRIPT: &str = include_str!("kwin.js");
const INTERFACE: &str = "org.switchboard.KWin";
const READY: &str = "ready";
const KWIN: &str = "org.kde.KWin";
const EXCHANGE: Duration = Duration::from_millis(1500);
const LIVENESS: Duration = Duration::from_secs(30);

static NEXT: AtomicU64 = AtomicU64::new(0);
static LATEST: Mutex<Option<Value>> = Mutex::new(None);

pub fn kde_session() -> bool {
    session_var("XDG_CURRENT_DESKTOP")
        .and_then(|d| d.into_string().ok())
        .is_some_and(|d| d.split(':').any(|part| part.eq_ignore_ascii_case("KDE")))
}

pub(super) fn kwin_available() -> bool {
    use std::os::unix::fs::PermissionsExt;
    let found = std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            std::fs::metadata(dir.join("busctl"))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    });
    found && busctl_blocking(&["status", KWIN])
}

fn busctl_blocking(args: &[&str]) -> bool {
    std::process::Command::new("busctl")
        .args(["--user", "--timeout=1"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn valid_kwin_address(address: &str) -> bool {
    let Some(inner) = address.strip_prefix('{').and_then(|a| a.strip_suffix('}')) else {
        return false;
    };
    let groups: Vec<&str> = inner.split('-').collect();
    groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|g| g.bytes().all(|c| c.is_ascii_hexdigit()))
}

pub fn kwin_script(tag: &str, focus: Option<&str>, watch: bool) -> String {
    let settings = json!({"tag": tag, "focus": focus, "watch": watch});
    format!("var switchboard = {settings};\n{SCRIPT}")
}

fn payload(line: &str, tag: &str) -> Option<String> {
    let message: Value = serde_json::from_str(line).ok()?;
    if message["interface"] != INTERFACE || message["member"] != "Report" {
        return None;
    }
    let data = message["payload"]["data"].as_array()?;
    if data.len() != 2 || data[0] != tag {
        return None;
    }
    data[1].as_str().map(String::from)
}

pub fn kwin_owner_changed(line: &str) -> bool {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return false;
    };
    message["interface"] == "org.freedesktop.DBus"
        && message["member"] == "NameOwnerChanged"
        && message["payload"]["data"][0] == KWIN
}

pub fn parse_kwin_report(line: &str, tag: &str) -> Option<Value> {
    let body = payload(line, tag).filter(|body| body != READY)?;
    serde_json::from_str(&body)
        .ok()
        .filter(|body: &Value| body["windows"].is_array())
}

pub fn kwin_active(report: &Value) -> Option<String> {
    report["active"]
        .as_str()
        .filter(|a| valid_kwin_address(a))
        .map(String::from)
}

pub fn parse_kwin_windows(report: &Value) -> Vec<Window> {
    let active = kwin_active(report);
    let mut out = Vec::new();
    for window in report["windows"].as_array().into_iter().flatten() {
        let (Some(address), Some(pid)) = (
            window["id"].as_str().filter(|a| valid_kwin_address(a)),
            window["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
        ) else {
            continue;
        };
        let coordinate = |key: &str| window[key].as_f64().map_or(0, |v| v.round() as i64);
        out.push(Window {
            address: address.into(),
            pid,
            class: window["class"].as_str().unwrap_or("").into(),
            title: window["title"].as_str().unwrap_or("").into(),
            tag: None,
            workspace: window["desktop"].as_i64().filter(|d| *d > 0).unwrap_or(0),
            at: (coordinate("x"), coordinate("y")),
            focused: active.as_deref() == Some(address),
        });
    }
    out
}

fn next_tag() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(
        "sb{}x{}x{nanos}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

async fn busctl(args: &[&str]) -> io::Result<String> {
    let output = Command::new("busctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    if !output.status.success() {
        return Err(io::Error::other(format!("busctl {} failed", args[0])));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn scripting(method: &str, args: &[&str]) -> io::Result<String> {
    let mut call = vec!["call", KWIN, "/Scripting", "org.kde.kwin.Scripting", method];
    call.extend_from_slice(args);
    busctl(&call).await
}

async fn load(path: &str, plugin: &str) -> io::Result<()> {
    let reply = scripting("loadScript", &["ss", path, plugin]).await?;
    let id = reply
        .trim()
        .strip_prefix("i ")
        .and_then(|id| id.parse::<i64>().ok());
    if id.is_none_or(|id| id < 0) {
        return Err(io::Error::other("kwin refused the script"));
    }
    scripting("start", &[]).await.map(drop)
}

async fn unload(plugin: &str) {
    let _ = scripting("unloadScript", &["s", plugin]).await;
}

async fn loaded(plugin: &str) -> io::Result<bool> {
    let reply = scripting("isScriptLoaded", &["s", plugin]).await?;
    Ok(reply.trim() == "b true")
}

// Unloads the watcher when the task ends, also when the runtime drops it at shutdown.
struct Loaded(Option<String>);

impl Loaded {
    async fn release(mut self) {
        if let Some(plugin) = self.0.take() {
            unload(&plugin).await;
        }
    }
}

impl Drop for Loaded {
    fn drop(&mut self) {
        let Some(plugin) = self.0.take() else {
            return;
        };
        busctl_blocking(&[
            "call",
            KWIN,
            "/Scripting",
            "org.kde.kwin.Scripting",
            "unloadScript",
            "s",
            &plugin,
        ]);
    }
}

// One name per daemon instance, so a restart replaces its own leftover and no other.
fn watch_plugin() -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    crate::config::runtime_dir().hash(&mut hasher);
    format!("switchboard-watch-{:016x}", hasher.finish())
}

struct Script(PathBuf);

impl Script {
    fn write(tag: &str, text: &str) -> io::Result<Script> {
        let dir = crate::config::runtime_dir();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("kwin-{tag}.js"));
        std::fs::write(&path, text)?;
        Ok(Script(path))
    }

    fn path(&self) -> io::Result<&str> {
        self.0
            .to_str()
            .ok_or_else(|| io::Error::other("script path is not UTF-8"))
    }
}

impl Drop for Script {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Monitor {
    _child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    tag: String,
}

impl Monitor {
    async fn open(tag: &str) -> io::Result<Monitor> {
        let rule = format!(
            "--match=type='method_call',interface='{INTERFACE}',member='Report',arg0='{tag}'"
        );
        let owner = format!(
            "--match=type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='{KWIN}'"
        );
        let mut child = Command::new("busctl")
            .args(["--user", "monitor", "--json=short", &rule, &owner])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("busctl monitor has no stdout"))?;
        let mut monitor = Monitor {
            _child: child,
            lines: BufReader::new(stdout).lines(),
            tag: tag.into(),
        };
        monitor.ready().await?;
        Ok(monitor)
    }

    // The monitor prints nothing until it sees a message, so ping until it echoes one.
    async fn ready(&mut self) -> io::Result<()> {
        let mut every = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                line = self.lines.next_line() => match line? {
                    Some(line) if payload(&line, &self.tag).as_deref() == Some(READY) => return Ok(()),
                    Some(_) => {}
                    None => return Err(io::Error::other("busctl monitor exited")),
                },
                _ = every.tick() => {
                    let _ = busctl(&["call", "org.freedesktop.DBus", "/", INTERFACE, "Report", "ss", &self.tag, READY]).await;
                }
            }
        }
    }

    async fn report(&mut self) -> io::Result<Value> {
        loop {
            let Some(line) = self.lines.next_line().await? else {
                return Err(io::Error::other("busctl monitor exited"));
            };
            if kwin_owner_changed(&line) {
                return Err(io::Error::other("kwin left the bus"));
            }
            if let Some(report) = parse_kwin_report(&line, &self.tag) {
                return Ok(report);
            }
        }
    }
}

async fn run_once(focus: Option<&str>) -> io::Result<Value> {
    let tag = next_tag();
    let plugin = format!("switchboard-{tag}");
    let script = Script::write(&tag, &kwin_script(&tag, focus, false))?;
    let exchange = async {
        let mut monitor = Monitor::open(&tag).await?;
        load(script.path()?, &plugin).await?;
        monitor.report().await
    };
    let result = tokio::time::timeout(EXCHANGE, exchange).await;
    unload(&plugin).await;
    result?
}

fn latest() -> Option<Value> {
    LATEST.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn remember(report: Option<Value>) {
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = report;
}

pub(super) async fn kwin_report() -> io::Result<Value> {
    match latest() {
        Some(report) => Ok(report),
        None => run_once(None).await,
    }
}

pub(super) async fn focus_kwin(address: &str) -> io::Result<()> {
    if !valid_kwin_address(address) {
        return Err(io::Error::other("invalid window address"));
    }
    let report = run_once(Some(address)).await?;
    if report["found"] != true {
        return Err(io::Error::other("kwin has no such window"));
    }
    Ok(())
}

pub(super) async fn watch_kwin(
    changed: Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    watch_kwin_checking(changed, active, LIVENESS).await
}

#[doc(hidden)]
pub async fn watch_kwin_checking(
    changed: Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
    every: Duration,
) {
    loop {
        let _ = watch_once(&changed, &active, every).await;
        remember(None);
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn watch_once(
    changed: &tokio::sync::Notify,
    active: &tokio::sync::watch::Sender<Option<String>>,
    every: Duration,
) -> io::Result<()> {
    let tag = next_tag();
    let plugin = watch_plugin();
    let script = Script::write(&tag, &kwin_script(&tag, None, true))?;
    let mut monitor = tokio::time::timeout(EXCHANGE, Monitor::open(&tag)).await??;
    unload(&plugin).await;
    let guard = Loaded(Some(plugin.clone()));
    let result = follow(&mut monitor, &plugin, script, changed, active, every).await;
    guard.release().await;
    result
}

async fn follow(
    monitor: &mut Monitor,
    plugin: &str,
    script: Script,
    changed: &tokio::sync::Notify,
    active: &tokio::sync::watch::Sender<Option<String>>,
    every: Duration,
) -> io::Result<()> {
    tokio::time::timeout(EXCHANGE, load(script.path()?, plugin)).await??;
    let first = tokio::time::timeout(EXCHANGE, monitor.report()).await;
    // KWin has read the file once it reports.
    drop(script);
    let mut report = first??;
    loop {
        let now = kwin_active(&report);
        active.send_if_modified(|old| {
            let differs = *old != now;
            *old = now;
            differs
        });
        remember(Some(report));
        changed.notify_one();
        report = loop {
            // A quiet watcher may have been unloaded by someone else.
            match tokio::time::timeout(every, monitor.report()).await {
                Ok(next) => break next?,
                Err(_) if loaded(plugin).await? => continue,
                Err(_) => return Err(io::Error::other("kwin dropped the watcher")),
            }
        };
    }
}

#[doc(hidden)]
pub fn clear_kwin_report() {
    remember(None);
}
