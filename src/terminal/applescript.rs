use crate::{
    route::WindowHint,
    terminal::{Pane, PaneHandle, Terminal, tty_number},
};
use serde_json::Value;
use std::{
    io,
    sync::Mutex,
    time::{Duration, Instant},
};

// Every request fails with this error once the user denies the Automation grant.
const NOT_AUTHORIZED: &str = "-1743";
pub const DENIED_BACKOFF: Duration = Duration::from_secs(60);

pub struct Grant {
    app: &'static str,
    held: Mutex<Option<(Instant, io::ErrorKind, String)>>,
}

impl Grant {
    pub const fn new(app: &'static str) -> Self {
        Self {
            app,
            held: Mutex::new(None),
        }
    }

    pub fn check(&self, now: Instant) -> io::Result<()> {
        let held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        match held.as_ref() {
            Some((until, kind, message)) if now < *until => {
                Err(io::Error::new(*kind, message.clone()))
            }
            _ => Ok(()),
        }
    }

    pub fn hold(&self, until: Instant, kind: io::ErrorKind, message: String) {
        *self.held.lock().unwrap_or_else(|e| e.into_inner()) = Some((until, kind, message));
    }

    pub fn failed(&self, stderr: &str, now: Instant) -> io::Error {
        if !stderr.contains(NOT_AUTHORIZED) {
            return io::Error::other(format!("osascript failed: {}", stderr.trim()));
        }
        let message = format!("Automation of {} not granted", self.app);
        self.hold(
            now + DENIED_BACKOFF,
            io::ErrorKind::PermissionDenied,
            message.clone(),
        );
        io::Error::new(io::ErrorKind::PermissionDenied, message)
    }
}

pub async fn run(
    program: &std::path::Path,
    grant: &Grant,
    args: &[&str],
    timeout: Duration,
) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output()).await??;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(grant.failed(&stderr, Instant::now()));
    }
    Ok(out.stdout)
}

pub async fn osascript(grant: &Grant, args: &[&str], timeout: Duration) -> io::Result<Vec<u8>> {
    run(
        std::path::Path::new("/usr/bin/osascript"),
        grant,
        args,
        timeout,
    )
    .await
}

pub fn script_args<'a>(lines: &[&'a str], argv: &[&'a str]) -> Vec<&'a str> {
    lines
        .iter()
        .flat_map(|line| ["-e", *line])
        .chain(argv.iter().copied())
        .collect()
}

// `list` holds `id` and `tty` as arrays of windows of tabs of terminals, and `current`
// as the id of the focused terminal of the front window, or null.
pub fn nested_panes(
    list: &Value,
    app: i32,
    terminal: Terminal,
    handle: impl Fn(&str) -> PaneHandle,
) -> Vec<Pane> {
    let current = &list["current"];
    let Some(windows) = list["tty"].as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (w, tabs) in windows.iter().enumerate() {
        let Some(tabs) = tabs.as_array() else {
            continue;
        };
        for (t, terminals) in tabs.iter().enumerate() {
            let Some(terminals) = terminals.as_array() else {
                continue;
            };
            for (s, path) in terminals.iter().enumerate() {
                let Some((path, tty)) = path
                    .as_str()
                    .and_then(|path| Some((path, tty_number(path)?)))
                else {
                    continue;
                };
                let id = &list["id"][w][t][s];
                out.push(Pane {
                    tty,
                    terminal,
                    handle: handle(path),
                    window: WindowHint::Pid(app),
                    focused: !id.is_null() && id == current,
                    tab: t as u64,
                    col: s as u64,
                    row: 0,
                    title: String::new(),
                });
            }
        }
    }
    out
}

// Whether `exe` is the executable `name` inside an app bundle.
pub fn is_bundle_executable(exe: &str, name: &str) -> bool {
    exe.strip_suffix(name)
        .and_then(|rest| rest.strip_suffix("/Contents/MacOS/"))
        .and_then(|bundle| bundle.rsplit('/').next())
        .and_then(|bundle| bundle.strip_suffix(".app"))
        .is_some_and(|bundle| !bundle.is_empty())
}

pub fn running_app(comm: &str, executable: &str) -> Option<i32> {
    crate::sys::recent(crate::sys::RECENT)
        .iter()
        .filter(|stat| stat.comm == comm)
        .find(|stat| {
            crate::sys::cmdline(stat.pid).is_some_and(|argv| {
                argv.first()
                    .is_some_and(|exe| is_bundle_executable(exe, executable))
            })
        })
        .map(|stat| stat.pid)
}
