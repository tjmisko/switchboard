//! `switchboard setup`: checks an install and reports what is wrong.

use crate::config;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const USAGE: &str =
    "setup --check | setup --wait-accessibility SECONDS | setup --dashboard-url";

/// The launchd jobs the installer owns.
const OWN_AGENTS: [&str; 2] = ["com.switchboard.daemon", "com.switchboard.ui"];
const POLL: Duration = Duration::from_secs(2);
const DASHBOARD_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Level::Ok => "ok  ",
            Level::Warn => "warn",
            Level::Fail => "FAIL",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Finding {
    pub check: &'static str,
    pub level: Level,
    pub detail: String,
}

/// What the running daemon says about itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Health {
    pub version: String,
    pub pid: u32,
    /// None where the platform has no such grant.
    pub accessibility: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Harness {
    pub name: &'static str,
    pub hooked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Agent {
    pub label: String,
    pub program: String,
}

#[derive(Debug, Default)]
pub struct Facts {
    /// The release this binary was installed as; None when run from a build tree.
    pub installed: Option<String>,
    pub health: Option<Health>,
    pub daemon_pids: Vec<u32>,
    /// launchd agents that start a switchboard binary.
    pub agents: Vec<Agent>,
    /// `switchboard` binaries on PATH that are not the installed one, in PATH order.
    pub shadows: Vec<PathBuf>,
    /// Harnesses whose config directory exists.
    pub harnesses: Vec<Harness>,
    /// The dashboard address and whether it answered; None when no dashboard is configured.
    pub dashboard: Option<(SocketAddr, bool)>,
    pub unsupported_desktop: Option<String>,
    pub desktop_missing: Option<String>,
}

pub fn evaluate(facts: &Facts) -> Vec<Finding> {
    let mut out = vec![daemon_finding(facts)];
    if let Some(finding) = version_finding(facts) {
        out.push(finding);
    }
    out.extend(agent_findings(&facts.agents));
    out.push(path_finding(&facts.shadows));
    out.extend(facts.harnesses.iter().map(hook_finding));
    if let Some(finding) = accessibility_finding(facts.health.as_ref()) {
        out.push(finding);
    }
    if let Some((address, answered)) = facts.dashboard {
        out.push(dashboard_finding(address, answered));
    }
    if let Some(desktop) = &facts.unsupported_desktop {
        let detail = format!("{desktop}: focus is not supported there yet");
        out.push(finding("desktop", Level::Warn, detail));
    }
    if let Some(missing) = &facts.desktop_missing {
        let detail = format!("focus needs {missing}");
        out.push(finding("desktop", Level::Warn, detail));
    }
    out
}

fn finding(check: &'static str, level: Level, detail: impl Into<String>) -> Finding {
    Finding {
        check,
        level,
        detail: detail.into(),
    }
}

fn daemon_finding(facts: &Facts) -> Finding {
    let pids = &facts.daemon_pids;
    if pids.len() > 1 {
        let list: Vec<String> = pids.iter().map(u32::to_string).collect();
        return finding(
            "daemon",
            Level::Fail,
            format!(
                "{} daemons are running (pids {}); stop all but one",
                pids.len(),
                list.join(", ")
            ),
        );
    }
    let Some(health) = &facts.health else {
        if pids.is_empty() {
            return finding("daemon", Level::Fail, "no daemon is running");
        }
        return finding(
            "daemon",
            Level::Fail,
            format!("pid {} does not answer health; restart it", pids[0]),
        );
    };
    finding(
        "daemon",
        Level::Ok,
        format!("pid {}, {}", health.pid, health.version),
    )
}

fn version_finding(facts: &Facts) -> Option<Finding> {
    let health = facts.health.as_ref()?;
    let Some(installed) = &facts.installed else {
        return Some(finding(
            "version",
            Level::Warn,
            "this binary is not an installed release; versions not compared",
        ));
    };
    if &health.version != installed {
        return Some(finding(
            "version",
            Level::Fail,
            format!(
                "installed {installed}, running {}; restart the daemon",
                health.version
            ),
        ));
    }
    Some(finding("version", Level::Ok, installed.clone()))
}

fn agent_findings(agents: &[Agent]) -> Vec<Finding> {
    agents
        .iter()
        .filter(|agent| !OWN_AGENTS.contains(&agent.label.as_str()))
        .map(|agent| {
            finding(
                "launchd",
                Level::Fail,
                format!("{} also starts {}; remove it", agent.label, agent.program),
            )
        })
        .collect()
}

fn path_finding(shadows: &[PathBuf]) -> Finding {
    if shadows.is_empty() {
        return finding("path", Level::Ok, "no other switchboard on PATH");
    }
    let list: Vec<String> = shadows.iter().map(|p| p.display().to_string()).collect();
    finding(
        "path",
        Level::Warn,
        format!("other switchboard binaries on PATH: {}", list.join(", ")),
    )
}

fn hook_finding(harness: &Harness) -> Finding {
    if harness.hooked {
        return finding(
            "hooks",
            Level::Ok,
            format!("{} hooks installed", harness.name),
        );
    }
    finding(
        "hooks",
        Level::Warn,
        format!("{} has no Switchboard hooks", harness.name),
    )
}

fn accessibility_finding(health: Option<&Health>) -> Option<Finding> {
    match health?.accessibility? {
        true => Some(finding("access", Level::Ok, "Accessibility granted")),
        false => Some(finding(
            "access",
            Level::Warn,
            "Accessibility not granted; focus raises the whole app, not the window",
        )),
    }
}

fn dashboard_finding(address: SocketAddr, answered: bool) -> Finding {
    if answered {
        return finding("dashboard", Level::Ok, format!("http://{address}"));
    }
    finding(
        "dashboard",
        Level::Fail,
        format!("http://{address} does not answer"),
    )
}

pub fn report(findings: &[Finding]) -> String {
    findings
        .iter()
        .map(|f| format!("{} {:<9} {}\n", f.level.tag(), f.check, f.detail))
        .collect()
}

pub fn failed(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.level == Level::Fail)
}

pub fn health_json() -> Value {
    json!({"version": crate::VERSION, "pid": std::process::id(), "accessibility": accessibility()})
}

#[cfg(target_os = "macos")]
fn accessibility() -> Option<bool> {
    Some(crate::sys::macos::ax_trusted(false))
}

#[cfg(not(target_os = "macos"))]
fn accessibility() -> Option<bool> {
    None
}

pub fn parse_health(text: &str) -> Option<Health> {
    let value: Value = serde_json::from_str(text.trim()).ok()?;
    Some(Health {
        version: value["version"].as_str()?.to_owned(),
        pid: u32::try_from(value["pid"].as_u64()?).ok()?,
        accessibility: value["accessibility"].as_bool(),
    })
}

/// Pids of processes that run a switchboard daemon: a `switchboard` binary with no arguments.
pub fn daemon_pids(ps: &str) -> Vec<u32> {
    ps.lines()
        .filter_map(|line| {
            let (pid, command) = line.trim_start().split_once(char::is_whitespace)?;
            let command = command.trim();
            let daemon = !command.contains(char::is_whitespace)
                && Path::new(command)
                    .file_name()
                    .is_some_and(|name| name == "switchboard");
            daemon.then(|| pid.parse().ok()).flatten()
        })
        .collect()
}

/// The label and program of a launchd plist that starts a switchboard binary.
pub fn plist_agent(text: &str) -> Option<Agent> {
    let label = string_after(text, "<key>Label</key>")?;
    let arguments = text.split_once("<key>ProgramArguments</key>")?.1;
    let program = string_after(arguments, "<array>")?;
    let starts_switchboard = Path::new(&program)
        .file_name()
        .is_some_and(|name| name == "switchboard" || name == "switchboard-launch");
    starts_switchboard.then_some(Agent { label, program })
}

fn string_after(text: &str, marker: &str) -> Option<String> {
    let rest = text.split_once(marker)?.1;
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    Some(rest[start..start + end].trim().to_owned())
}

/// The release a binary runs from: `<root>/releases/<version>/switchboard`.
pub fn release_of(exe: &Path) -> Option<(PathBuf, String)> {
    let release = exe.parent()?;
    let releases = release.parent()?;
    if releases.file_name()? != "releases" {
        return None;
    }
    Some((
        releases.parent()?.to_path_buf(),
        release.file_name()?.to_str()?.to_owned(),
    ))
}

pub fn hooked(name: &str, config: &Path) -> bool {
    match name {
        "Pi" => config.join("agent/extensions/switchboard.ts").exists(),
        _ => std::fs::read_to_string(config).is_ok_and(|text| text.contains("switchboard-hook")),
    }
}

pub async fn run(args: &[&str]) -> io::Result<()> {
    match args {
        ["--check"] => check().await,
        ["--wait-accessibility", seconds] => {
            let seconds: u64 = seconds.parse().map_err(|_| io::Error::other(USAGE))?;
            wait_accessibility(Duration::from_secs(seconds)).await
        }
        ["--dashboard-url"] => {
            if let Some(address) = config::listen_address()? {
                println!("http://{address}");
            }
            Ok(())
        }
        _ => Err(io::Error::other(USAGE)),
    }
}

async fn check() -> io::Result<()> {
    let findings = evaluate(&gather().await?);
    print!("{}", report(&findings));
    if failed(&findings) {
        std::process::exit(1);
    }
    Ok(())
}

async fn wait_accessibility(limit: Duration) -> io::Result<()> {
    let started = Instant::now();
    loop {
        let health = ask_health().await;
        match health.as_ref().map(|h| h.accessibility) {
            Some(None) => {
                println!("Accessibility: not needed on this system");
                return Ok(());
            }
            Some(Some(true)) => {
                println!("Accessibility: granted");
                return Ok(());
            }
            _ => {}
        }
        if started.elapsed() >= limit {
            let reason = match health {
                None => "the daemon does not answer",
                Some(_) => "not granted",
            };
            return Err(io::Error::other(format!(
                "Accessibility: {reason} after {}s",
                limit.as_secs()
            )));
        }
        tokio::time::sleep(POLL).await;
    }
}

async fn ask_health() -> Option<Health> {
    let reply = crate::nav::client(&config::commands_socket(), "health")
        .await
        .ok()?;
    parse_health(&reply)
}

async fn gather() -> io::Result<Facts> {
    let exe = std::env::current_exe().and_then(std::fs::canonicalize)?;
    let installed = release_of(&exe).map(|(_, version)| version);
    let home =
        PathBuf::from(std::env::var_os("HOME").ok_or_else(|| io::Error::other("HOME is not set"))?);
    let dashboard = config::listen_address()?.map(|address| (address, answers(address)));
    Ok(Facts {
        installed,
        health: ask_health().await,
        daemon_pids: daemon_pids(&ps()?),
        agents: launch_agents(&home.join("Library/LaunchAgents")),
        shadows: shadows(&exe, std::env::var_os("PATH").unwrap_or_default()),
        harnesses: harnesses(&home),
        dashboard,
        unsupported_desktop: unsupported_desktop(),
        desktop_missing: desktop_missing().await,
    })
}

#[cfg(target_os = "linux")]
fn unsupported_desktop() -> Option<String> {
    crate::wm::unsupported_desktop()
}

#[cfg(not(target_os = "linux"))]
fn unsupported_desktop() -> Option<String> {
    None
}

#[doc(hidden)]
#[cfg(target_os = "linux")]
pub async fn desktop_missing() -> Option<String> {
    crate::wm::Wm::detect()?.missing().await.map(String::from)
}

#[doc(hidden)]
#[cfg(not(target_os = "linux"))]
pub async fn desktop_missing() -> Option<String> {
    None
}

fn ps() -> io::Result<String> {
    let uid = rustix::process::getuid().as_raw().to_string();
    let output = std::process::Command::new("ps")
        .args(["-U", &uid, "-o", "pid=,args="])
        .output()?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn launch_agents(dir: &Path) -> Vec<Agent> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut agents: Vec<Agent> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "plist"))
        .filter_map(|entry| std::fs::read_to_string(entry.path()).ok())
        .filter_map(|text| plist_agent(&text))
        .collect();
    agents.sort_by(|a, b| a.label.cmp(&b.label));
    agents
}

fn shadows(exe: &Path, path: std::ffi::OsString) -> Vec<PathBuf> {
    std::env::split_paths(&path)
        .map(|dir| dir.join("switchboard"))
        .filter(|candidate| candidate.is_file())
        .filter(|candidate| std::fs::canonicalize(candidate).ok().as_deref() != Some(exe))
        .collect()
}

fn harnesses(home: &Path) -> Vec<Harness> {
    let known = [
        (
            "Claude Code",
            home.join(".claude"),
            home.join(".claude/settings.json"),
        ),
        ("Codex", home.join(".codex"), home.join(".codex/hooks.json")),
        ("Pi", home.join(".pi"), home.join(".pi")),
    ];
    known
        .into_iter()
        .filter(|(_, dir, _)| dir.is_dir())
        .map(|(name, _, config)| Harness {
            name,
            hooked: hooked(name, &config),
        })
        .collect()
}

fn answers(address: SocketAddr) -> bool {
    let Ok(mut stream) = TcpStream::connect_timeout(&address, DASHBOARD_TIMEOUT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(DASHBOARD_TIMEOUT));
    let request = format!("GET /api/live HTTP/1.0\r\nHost: {address}\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut head = [0u8; 12];
    stream.read_exact(&mut head).is_ok() && head.starts_with(b"HTTP/1.") && &head[9..12] == b"200"
}
