//! Agent harness types, capabilities, and per-harness differences the core reads.

use crate::process::DAEMON;
use std::str::FromStr;

const CUSTOM_LINES: usize = 32;
const CUSTOM_WORDS: usize = 16;
const CUSTOM_WORD_BYTES: usize = 64;
const COMM_BYTES: usize = 15;
const CUSTOM_FILE_BYTES: u64 = 16 * 1024;
const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh"];

pub type Skipped = Vec<(usize, &'static str)>;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Source {
    len: u8,
    bytes: [u8; 32],
}

impl Source {
    pub fn parse(s: &str) -> Option<Source> {
        if s.is_empty() || s.len() > 32 {
            return None;
        }
        if !s
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        {
            return None;
        }
        if Harness::from_str(s).is_ok() {
            return None;
        }
        let mut bytes = [0; 32];
        bytes[..s.len()].copy_from_slice(s.as_bytes());
        Some(Source {
            len: s.len() as u8,
            bytes,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len as usize]).unwrap_or_default()
    }
}

/// Harness rules: the per-harness differences the core reads.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct HarnessRules {
    pub binds_on_closing_hook: bool,
    pub rescans_on_run_end: bool,
    pub wakes: bool,
    pub batch_verbs: &'static [&'static str],
    pub interactive_flags: &'static [&'static str],
    pub user_input_tools: &'static [&'static str],
    pub tool_runner: Option<ToolRunner>,
    pub session_env: Option<&'static str>,
    pub roots_by_cwd: bool,
    pub transcript_scan: bool,
    pub metered: bool,
    pub setup: Option<Setup>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Setup {
    pub label: &'static str,
    // Relative to the home directory, as are the hook paths.
    pub config_dir: &'static str,
    pub hook: HookMarker,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum HookMarker {
    Contains(&'static str, &'static str),
    Exists(&'static str),
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ToolRunner {
    Snapshot,
    Script,
}

/// Harness: the program that runs an agent.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Harness {
    Claude,
    Codex,
    Pi,
    Opencode,
    External(Source),
}

impl Harness {
    pub const ALL: [Harness; 4] = [Self::Claude, Self::Codex, Self::Pi, Self::Opencode];

    pub fn rules(self) -> HarnessRules {
        match self {
            Harness::Codex => HarnessRules {
                binds_on_closing_hook: false,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[
                    "exec",
                    "review",
                    "login",
                    "logout",
                    "mcp",
                    "mcp-server",
                    "doctor",
                    "app-server",
                ],
                interactive_flags: &[],
                user_input_tools: &["request_user_input"],
                tool_runner: None,
                session_env: Some("CODEX_THREAD_ID"),
                roots_by_cwd: false,
                transcript_scan: true,
                metered: false,
                setup: Some(Setup {
                    label: "Codex",
                    config_dir: ".codex",
                    hook: HookMarker::Contains(".codex/hooks.json", "switchboard-hook"),
                }),
            },
            Harness::Claude => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: true,
                wakes: true,
                batch_verbs: &["mcp", "doctor", "update", "install", "daemon"],
                interactive_flags: &["-p", "--print"],
                user_input_tools: &["AskUserQuestion", "ExitPlanMode"],
                tool_runner: Some(ToolRunner::Snapshot),
                session_env: Some("CLAUDE_CODE_SESSION_ID"),
                roots_by_cwd: true,
                transcript_scan: true,
                metered: false,
                setup: Some(Setup {
                    label: "Claude Code",
                    config_dir: ".claude",
                    hook: HookMarker::Contains(".claude/settings.json", "switchboard-hook"),
                }),
            },
            Harness::Pi => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[],
                interactive_flags: &[],
                user_input_tools: &[],
                tool_runner: Some(ToolRunner::Script),
                session_env: Some("PI_SESSION_ID"),
                roots_by_cwd: true,
                transcript_scan: true,
                metered: true,
                setup: Some(Setup {
                    label: "Pi",
                    config_dir: ".pi",
                    hook: HookMarker::Exists(".pi/agent/extensions/switchboard.ts"),
                }),
            },
            Harness::Opencode => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[
                    "upgrade",
                    "update",
                    "uninstall",
                    "acp",
                    "api",
                    "debug",
                    "auth",
                    "mcp",
                    "plugin",
                    "models",
                    "stats",
                    "run",
                    "session",
                    "service",
                    "reload",
                    "machine",
                    "pair",
                    "serve",
                ],
                interactive_flags: &[],
                user_input_tools: &[],
                // Tools run under the background server, not under the TUI process.
                tool_runner: None,
                session_env: Some("OPENCODE_SESSION_ID"),
                roots_by_cwd: true,
                transcript_scan: false,
                metered: true,
                setup: None,
            },
            Harness::External(_) => HarnessRules {
                binds_on_closing_hook: true,
                rescans_on_run_end: false,
                wakes: false,
                batch_verbs: &[],
                interactive_flags: &[],
                user_input_tools: &[],
                tool_runner: None,
                session_env: None,
                roots_by_cwd: true,
                transcript_scan: false,
                metered: true,
                setup: None,
            },
        }
    }

    pub fn session_envs() -> impl Iterator<Item = (&'static str, Harness)> {
        Self::ALL
            .into_iter()
            .filter_map(|harness| Some((harness.rules().session_env?, harness)))
    }

    pub fn tool_runner(self, comm: &str, args: &[String]) -> Option<String> {
        if !SHELLS.contains(&comm) || args.get(1).map(String::as_str) != Some("-c") {
            return None;
        }
        let script = args.get(2)?;
        match self.rules().tool_runner? {
            ToolRunner::Snapshot if script.contains("shell-snapshots/snapshot-") => {
                Some(crate::process::shell_command(args).unwrap_or_else(|| script.clone()))
            }
            ToolRunner::Snapshot => None,
            ToolRunner::Script => Some(script.clone()),
        }
    }

    pub fn still_live(self, key: crate::process::ProcessKey) -> bool {
        crate::process::snapshot(key, &[]).is_some_and(|p| p.harness == self)
    }

    pub fn process_name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Pi => "pi",
            Harness::Opencode => "opencode",
            Harness::External(_) => "external",
        }
    }

    /// Match the basename of `argv[0]`, for binaries whose comm is not their name
    /// (a native install is named by its version).
    pub fn from_argv0(args: &[String]) -> Option<Self> {
        let name = args.first()?.rsplit('/').next()?;
        name.parse().ok()
    }

    pub fn name(&self) -> &str {
        match self {
            Harness::External(source) => source.as_str(),
            Harness::Claude | Harness::Codex | Harness::Pi | Harness::Opencode => {
                self.process_name()
            }
        }
    }

    pub fn from_comm<'a>(
        comm: &str,
        customs: &'a [Custom],
    ) -> Option<(Harness, Option<&'a Custom>)> {
        if let Ok(harness) = comm.parse() {
            return Some((harness, None));
        }
        let custom = customs.iter().find(|c| c.comm == comm)?;
        Some((Harness::External(custom.source), Some(custom)))
    }

    pub fn configured(name: &str, customs: &[Custom]) -> Option<Harness> {
        if let Ok(harness) = name.parse() {
            return Some(harness);
        }
        customs
            .iter()
            .find(|c| c.source.as_str() == name)
            .map(|c| Harness::External(c.source))
    }

    pub fn from_name(s: &str) -> Option<Harness> {
        s.parse()
            .ok()
            .or_else(|| Source::parse(s).map(Harness::External))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct HarnessParseError;

impl FromStr for Harness {
    type Err = HarnessParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|h| h.process_name() == s)
            .ok_or(HarnessParseError)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Custom {
    pub source: Source,
    pub comm: String,
    pub batch: Vec<String>,
}

impl Custom {
    pub fn interactive(&self, args: &[String]) -> bool {
        !args
            .iter()
            .skip(1)
            .any(|arg| self.batch.contains(arg) || DAEMON.contains(&arg.as_str()))
    }
}

pub fn parse_customs(text: &str) -> (Vec<Custom>, Skipped) {
    let mut customs: Vec<Custom> = Vec::new();
    let mut skipped = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let line = line.split('#').next().unwrap_or_default();
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else { continue };
        if customs.len() >= CUSTOM_LINES {
            skipped.push((number, "too many lines"));
            continue;
        }
        let Some(source) = Source::parse(name) else {
            skipped.push((number, "bad name"));
            continue;
        };
        let Some(comm) = words.next() else {
            skipped.push((number, "missing comm"));
            continue;
        };
        if comm.len() > COMM_BYTES || comm.bytes().any(|b| b.is_ascii_control()) {
            skipped.push((number, "bad comm"));
            continue;
        }
        if SHELLS.contains(&comm) {
            skipped.push((number, "comm is a shell"));
            continue;
        }
        if Harness::from_str(comm).is_ok() {
            skipped.push((number, "comm is built in"));
            continue;
        }
        if customs.iter().any(|c| c.comm == comm) {
            skipped.push((number, "duplicate comm"));
            continue;
        }
        let batch: Vec<String> = words.map(str::to_owned).collect();
        if batch.len() > CUSTOM_WORDS || batch.iter().any(|w| w.len() > CUSTOM_WORD_BYTES) {
            skipped.push((number, "bad words"));
            continue;
        }
        customs.push(Custom {
            source,
            comm: comm.to_owned(),
            batch,
        });
    }
    (customs, skipped)
}

pub fn load_customs() -> std::io::Result<(Vec<Custom>, Skipped)> {
    read_customs(&crate::config::harnesses_path())
}

pub fn read_customs(path: &std::path::Path) -> std::io::Result<(Vec<Custom>, Skipped)> {
    match read_capped(path) {
        Ok(Some(text)) => Ok(parse_customs(&text)),
        Ok(None) => Ok((Vec::new(), vec![(0, "file too large")])),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok((Vec::new(), Vec::new())),
        Err(error) => Err(std::io::Error::new(
            error.kind(),
            format!("{}: {error}", path.display()),
        )),
    }
}

fn read_capped(path: &std::path::Path) -> std::io::Result<Option<String>> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        // Non-blocking, so a FIFO at the path cannot stall startup; the value differs by OS.
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular file"));
    }
    let mut text = String::new();
    let read = file.take(CUSTOM_FILE_BYTES + 1).read_to_string(&mut text)?;
    if read as u64 > CUSTOM_FILE_BYTES {
        return Ok(None);
    }
    Ok(Some(text))
}
