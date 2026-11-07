use crate::{
    config,
    process::{self, ProcessKey},
};
use rustix::{
    fs::inotify,
    process::{Pid, PidfdFlags, Signal, pidfd_open, pidfd_send_signal},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io,
    mem::MaybeUninit,
    os::{fd::OwnedFd, unix::fs::PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::io::unix::AsyncFd;

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn key_string(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
        .replace(' ', "\\s")
}

pub fn atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("next");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

pub fn mode() -> io::Result<String> {
    let path = config::state_dir().join("display-mode");
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => "chips".into(),
        Err(error) => return Err(error),
    };
    if matches!(text.trim(), "chips" | "circles") {
        Ok(text.trim().into())
    } else {
        Err(io::Error::other("display mode must be chips or circles"))
    }
}

pub fn set_mode(requested: &str) -> io::Result<String> {
    let dir = config::state_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let lock = std::fs::File::create(dir.join("display-mode.lock"))?;
    lock.lock()?;
    let next = match requested {
        "chips" => "chips",
        "circles" => "circles",
        "toggle" => {
            if mode()? == "chips" {
                "circles"
            } else {
                "chips"
            }
        }
        _ => {
            return Err(io::Error::other(
                "display mode must be chips, circles, or toggle",
            ));
        }
    };
    atomic(&dir.join("display-mode"), format!("{next}\n").as_bytes())?;
    Ok(next.into())
}

pub fn projects() -> Value {
    std::fs::read(crate::names::path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(Value::Null)
}

pub fn display_name(row: &Value, names: &Value) -> (String, String, String) {
    let project = row["project"].as_str().unwrap_or_default();
    let cwd = row["cwd"].as_str().unwrap_or_default();
    let rule = names["projects"].as_object().and_then(|rules| {
        rules
            .iter()
            .filter(|(key, _)| {
                **key == project
                    || **key == cwd
                    || cwd
                        .strip_prefix(key.as_str())
                        .is_some_and(|tail| tail.starts_with('/'))
            })
            .max_by_key(|(key, _)| key.len())
            .map(|(_, rule)| rule)
    });
    let own = (!cwd.is_empty())
        .then(|| crate::names::lookup(Path::new(cwd)))
        .flatten()
        .unwrap_or_default();
    let short = own
        .short
        .or_else(|| rule.and_then(|r| r["canonical"].as_str()).map(str::to_owned))
        .unwrap_or_else(|| project.to_owned());
    let full = own
        .full
        .or_else(|| rule.and_then(|r| r["full"].as_str()).map(str::to_owned))
        .unwrap_or_else(|| project.to_owned());
    let title = row["title"].as_str().unwrap_or_default();
    let task = if title == row["agent"].as_str().unwrap_or_default() || title == project {
        String::new()
    } else {
        task_title(title, &[&short, &full, project])
    };
    (short, full, task)
}

fn title_words(s: &str) -> Vec<&str> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

pub fn task_title(name: &str, projects: &[&str]) -> String {
    let mut words = title_words(name);
    let mut prefixes: Vec<Vec<&str>> = projects.iter().map(|p| title_words(p)).collect();
    prefixes.sort_by_key(|p| std::cmp::Reverse(p.len()));
    if let Some(prefix) = prefixes.iter().find(|p| {
        !p.is_empty()
            && p.len() <= words.len()
            && p.iter().zip(&words).all(|(a, b)| a.to_lowercase() == b.to_lowercase())
    }) {
        words.drain(..prefix.len());
    }
    words
        .iter()
        .take(5)
        .map(|w| {
            let lower = w.to_lowercase();
            let mut chars = lower.chars();
            chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn selector(row: &Value) -> String {
    if row["remote"] == true
        && let Some(selector) = row["selector"].as_str()
    {
        return selector.to_owned();
    }
    format!(
        "boot:{}:pid:{}:start:{}",
        row["boot"].as_str().unwrap_or_default(),
        row["pid"].as_i64().unwrap_or(0),
        row["starttime"].as_u64().unwrap_or(0)
    )
}

pub struct Presentation {
    pub frame: Value,
    pub ini: String,
    pub slots: Vec<Value>,
}

pub fn fit(labels: &[String], width: f64) -> Vec<String> {
    let lengths: Vec<_> = labels.iter().map(|s| s.chars().count()).collect();
    let mut allowed = lengths.clone();
    let budget =
        (((width - labels.len() as f64 * 24.) / 8.05).max(0.) as usize).max(labels.len() * 3);
    while allowed.iter().sum::<usize>() > budget {
        let Some((index, _)) = allowed
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, n)| **n > 3)
            .max_by_key(|(_, n)| **n)
        else {
            break;
        };
        allowed[index] -= 1;
    }
    labels
        .iter()
        .zip(allowed)
        .zip(lengths)
        .map(|((text, count), original)| {
            if count >= original {
                text.clone()
            } else {
                format!(
                    "{}…",
                    text.chars()
                        .take(count.saturating_sub(1))
                        .collect::<String>()
                )
            }
        })
        .collect()
}

pub fn presentation(
    view: &Value,
    names: &Value,
    mode: &str,
    connected: bool,
    visible: bool,
    owner: ProcessKey,
    now: i64,
) -> Presentation {
    let rows = view["targets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut sessions = Vec::new();
    let mut slots = Vec::new();
    if connected {
        for (index, row) in rows.iter().enumerate() {
            let status = match row["status"].as_u64() {
                Some(1) => "working",
                Some(2) => "idle",
                Some(3) => "permission",
                Some(4) => "delegating",
                Some(5) => "suspended",
                Some(6) => "limited",
                _ => "unknown",
            };
            let mut classes = vec![if status == "delegating" {
                "working"
            } else {
                status
            }];
            if status == "delegating" {
                classes.push("delegating");
            }
            if row["focused"] == true {
                classes.push("focused");
            }
            if row["stale"] == true {
                classes.push("stale");
            }
            let suspended = row["suspended"] == true || row["status"] == 5;
            if suspended && status != "suspended" {
                classes.push("suspended");
            }
            let (project, full, task) = display_name(row, names);
            let label = if task.is_empty() {
                project.clone()
            } else if project.is_empty() {
                task.clone()
            } else {
                format!("{project} {task}")
            };
            let since = row["status_since"]
                .as_i64()
                .or_else(|| row["observed_at"].as_i64())
                .unwrap_or(now);
            let age = (now - since).max(0) / 60000;
            let up = (now - row["observed_at"].as_i64().unwrap_or(now)).max(0) / 60000;
            let colour = match status {
                "working" | "delegating" => "#a6e3a1",
                "idle" => "#f9e2af",
                "permission" => "#f38ba8",
                "limited" => "#fab387",
                _ => "#9399b2",
            };
            let cwd = row["cwd"].as_str().unwrap_or_default();
            let state = if suspended && status != "suspended" {
                format!("{status} · suspended")
            } else {
                format!("{status} · {age}m")
            };
            let tooltip = format!(
                "<span variant='small-caps'>{}</span>  <span foreground='#9399b2'>{}</span>\n<span foreground='{colour}'>● {state}</span>\n{}\n<span foreground='#9399b2'>up {up}m · pid {} · {}</span>",
                escape(&full.to_lowercase()),
                escape(cwd),
                escape(&task),
                row["pid"],
                match row["children"].as_u64().unwrap_or(0) {
                    1 => "1 child".to_owned(),
                    n => format!("{n} children"),
                }
            );
            let select = selector(row);
            sessions.push(json!({"key": select, "index": index, "pid": row["pid"], "label": label, "status": status,
                "classes": classes, "suspended": suspended, "focused": row["focused"] == true, "navigable": row["navigable"].as_bool().unwrap_or_else(|| row["tty"].as_i64().is_some_and(|tty| tty != 0)),
                "focus_selector": select, "tooltip": if suspended && status != "suspended" { format!("{label}\n{status} · suspended") } else { format!("{label}\n{status}") }, "tooltip_markup": tooltip}));
            let fitted: String = task.chars().take(36).collect();
            slots.push(json!({"text": format!("<span size='90%'><b>{}</b>{}</span>", escape(&project), if fitted.is_empty() { String::new() } else { format!(" {}{}", escape(&fitted), if fitted != task { "…" } else { "" }) }),
                "tooltip": tooltip, "class": classes, "alt": classes[0], "selector": select}));
        }
    }
    while slots.len() < 10 {
        slots.push(json!({"text":"", "class":["empty"]}));
    }
    slots.truncate(10);
    let width = std::env::var("SWITCHBOARD_WAYBAR_WIDTH")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n > 0.)
        .unwrap_or(1400.);
    let labels: Vec<_> = sessions
        .iter()
        .take(10)
        .map(|s| s["label"].as_str().unwrap_or_default().to_owned())
        .collect();
    let fitted = fit(&labels, width);
    for (index, label) in fitted.iter().enumerate() {
        let project = display_name(&rows[index], names).0;
        let prefix: String = label.chars().take(project.chars().count()).collect();
        let tail: String = label.chars().skip(project.chars().count()).collect();
        slots[index]["text"] = format!(
            "<span size='90%'><b>{}</b>{}</span>",
            escape(&prefix),
            escape(&tail)
        )
        .into();
    }
    let frame = json!({"version":1, "mode":mode, "connected":connected, "visible":visible, "publisher_pid":owner.pid, "publisher_started":owner.starttime, "sessions":sessions});
    let mut ini = format!(
        "[display]\nversion=1\nmode={mode}\nconnected={connected}\nvisible={visible}\npublisher_pid={}\npublisher_started={}\ncount={}\n",
        owner.pid,
        owner.starttime,
        sessions.len()
    );
    for (index, session) in sessions.iter().enumerate() {
        ini.push_str(&format!(
            "\n[session-{index}]\nkey={}\nselector={}\ntooltip={}\ntooltip_markup={}\nclasses={}\n",
            key_string(session["key"].as_str().unwrap()),
            key_string(session["focus_selector"].as_str().unwrap()),
            key_string(session["tooltip"].as_str().unwrap()),
            key_string(session["tooltip_markup"].as_str().unwrap()),
            session["classes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| format!("{};", key_string(v.as_str().unwrap()).replace(';', "\\;")))
                .collect::<String>()
        ));
    }
    Presentation { frame, ini, slots }
}

pub fn live_owner(view: &Value) -> Option<ProcessKey> {
    let pid = i32::try_from(view["publisher_pid"].as_i64()?).ok()?;
    let key = process::key_for_pid(pid)?;
    if process::definitely_dead(key) {
        return None;
    }
    (key.starttime == view["publisher_started"].as_u64()?
        && format!("{:032x}", key.boot) == view["publisher_boot"].as_str()?)
    .then_some(key)
}

fn open_pidfd(key: ProcessKey) -> io::Result<OwnedFd> {
    let pid = Pid::from_raw(key.pid).ok_or_else(|| io::Error::other("invalid PID"))?;
    let fd = pidfd_open(pid, PidfdFlags::NONBLOCK)?;
    if process::key_for_pid(key.pid) != Some(key) {
        return Err(io::Error::other("process lifetime ended"));
    }
    Ok(fd)
}

fn ready(dir: &Path) -> Option<(ProcessKey, OwnedFd)> {
    let line = std::fs::read_to_string(dir.join("waybar.ready")).ok()?;
    let (pid, start) = line.trim().split_once(' ')?;
    let key = process::key_for_pid(pid.parse().ok()?)?;
    if key.starttime != start.parse::<u64>().ok()? {
        return None;
    }
    let stat = procfs::process::Process::new(key.pid).ok()?.stat().ok()?;
    if stat.comm != "waybar" {
        return None;
    }
    Some((key, open_pidfd(key).ok()?))
}

pub fn slot(index: usize) -> io::Result<String> {
    if index >= 10 {
        return Err(io::Error::other("Waybar slot must be 0..9"));
    }
    let dir = config::runtime_dir();
    if index == 0 {
        let stat = procfs::process::Process::myself()
            .and_then(|p| p.stat())
            .map_err(io::Error::other)?;
        if let Some(parent) = process::key_for_pid(stat.ppid)
            && procfs::process::Process::new(parent.pid)
                .and_then(|p| p.stat())
                .is_ok_and(|s| s.comm == "waybar")
        {
            atomic(
                &dir.join("waybar.ready"),
                format!("{} {}\n", parent.pid, parent.starttime).as_bytes(),
            )?;
        }
    }
    std::fs::read_to_string(dir.join(format!("slot-{index}.json")))
}

fn drain(fd: &OwnedFd) -> io::Result<bool> {
    let mut buf = [MaybeUninit::uninit(); 8192];
    let mut events = inotify::Reader::new(fd, &mut buf);
    let mut changed = false;
    loop {
        match events.next() {
            Ok(event) => {
                changed |= event.file_name().is_none_or(|name| {
                    matches!(
                        name.to_bytes(),
                        b"live.json"
                            | b"display-mode"
                            | b"waybar.ready"
                            | b"waybar-hidden"
                            | b"projects.json"
                            | b"waybar.refresh"
                    )
                });
            }
            Err(rustix::io::Errno::AGAIN) => break,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(changed)
}

pub async fn run() -> io::Result<()> {
    let dir = config::runtime_dir();
    let state = config::state_dir();
    for path in [&dir, &state] {
        std::fs::create_dir_all(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    let lock = std::fs::File::create(dir.join("waybar.lock"))?;
    lock.try_lock()
        .map_err(|_| io::Error::other("Waybar publisher already running"))?;
    let owner = process::key_for_pid(std::process::id() as i32)
        .ok_or_else(|| io::Error::other("publisher identity"))?;
    let notify = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)?;
    let names_dir = crate::names::path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let _ = std::fs::create_dir_all(&names_dir);
    for path in [
        &dir,
        &state,
        &names_dir,
        &PathBuf::from("/tmp/hypr-float-center"),
    ] {
        if path.is_dir() {
            inotify::add_watch(
                &notify,
                path,
                inotify::WatchFlags::MOVED_TO
                    | inotify::WatchFlags::CLOSE_WRITE
                    | inotify::WatchFlags::CREATE
                    | inotify::WatchFlags::DELETE,
            )?;
        }
    }
    let notify = AsyncFd::new(notify)?;
    let mut files = HashMap::<PathBuf, Vec<u8>>::new();
    let mut dirty = [true; 10];
    let mut previous_ready = None;
    let mut child: Option<tokio::process::Child> = None;
    let mut daemon: Option<AsyncFd<OwnedFd>> = None;
    let mut daemon_key = None;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let combined = config::config_home()
        .join("waybar/.switchboard-combined-v1")
        .exists();
    let no_launch = std::env::var_os("SWITCHBOARD_WAYBAR_NO_LAUNCH").is_some();
    loop {
        let view: Value = std::fs::read(config::feed_path())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Value::Null);
        let key = live_owner(&view);
        if key != daemon_key {
            daemon = key
                .and_then(|key| open_pidfd(key).ok())
                .and_then(|fd| AsyncFd::new(fd).ok());
            daemon_key = key;
        }
        let mode = mode()?;
        let visible = !Path::new("/tmp/hypr-float-center/waybar-hidden").exists();
        let render = presentation(
            &view,
            &projects(),
            &mode,
            key.is_some(),
            visible,
            owner,
            chrono::Utc::now().timestamp_millis(),
        );
        let wants_bottom =
            mode == "chips" && visible && !render.frame["sessions"].as_array().unwrap().is_empty();
        let mut outputs = vec![
            (
                dir.join("display.json"),
                format!("{}\n", render.frame).into_bytes(),
            ),
            (dir.join("waybar-circles.ini"), render.ini.into_bytes()),
        ];
        for (index, slot) in render.slots.iter().enumerate() {
            let path = dir.join(format!("slot-{index}.json"));
            let bytes = format!("{slot}\n").into_bytes();
            if files.get(&path) != Some(&bytes) {
                dirty[index] = true;
            }
            outputs.push((path, bytes));
        }
        for (path, bytes) in outputs {
            if files.get(&path) != Some(&bytes) {
                atomic(&path, &bytes)?;
                files.insert(path, bytes);
            }
        }
        if let Some(process) = child.as_mut()
            && process.try_wait()?.is_some()
        {
            child = None;
        }
        if !combined && !no_launch {
            if wants_bottom && child.is_none() {
                let config = std::env::var_os("SWITCHBOARD_WAYBAR_CONFIG")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| config::config_home().join("waybar/claude.switchboard.jsonc"));
                let mut cmd = tokio::process::Command::new("waybar");
                cmd.args(["-c"]).arg(config).kill_on_drop(true);
                child = Some(cmd.spawn()?);
            } else if !wants_bottom && let Some(mut process) = child.take() {
                process.kill().await?;
                process.wait().await?;
            }
        }
        if let Some((key, fd)) = ready(&dir) {
            if previous_ready != Some(key) {
                dirty.fill(true);
                previous_ready = Some(key);
            }
            if combined && !no_launch {
                let previous: Value = std::fs::read(dir.join("bottom-visible.json"))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or(Value::Null);
                let shown = previous["pid"] == key.pid
                    && previous["starttime"] == key.starttime
                    && previous["visible"] == true;
                if shown != wants_bottom {
                    pidfd_send_signal(&fd, Signal::USR2)?;
                    atomic(
                        &dir.join("bottom-visible.json"),
                        json!({"pid":key.pid,"starttime":key.starttime,"visible":wants_bottom})
                            .to_string()
                            .as_bytes(),
                    )?;
                }
            }
            if !no_launch {
                for (index, pending) in dirty.iter_mut().enumerate() {
                    if *pending {
                        let signal = unsafe { Signal::from_raw_unchecked(35 + index as i32) };
                        if pidfd_send_signal(&fd, signal).is_ok() {
                            *pending = false;
                        }
                    }
                }
            }
        }
        tokio::select! {
            result = notify.readable() => {
                let mut guard = result?;
                let changed = drain(notify.get_ref())?;
                guard.clear_ready();
                if !changed { continue; }
            },
            _ = async { match daemon.as_ref() { Some(fd) => { let _ = fd.readable().await; }, None => std::future::pending().await } } => { daemon = None; daemon_key = None; },
            _ = tokio::time::sleep(Duration::from_secs(2)) => {},
            _ = tokio::signal::ctrl_c() => break,
            _ = term.recv() => break,
        }
    }
    if let Some(mut process) = child {
        process.kill().await?;
        process.wait().await?;
    }
    Ok(())
}
