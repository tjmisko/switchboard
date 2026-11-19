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
    pub takes_snapshots: bool,
    pub rescans_on_run_end: bool,
    pub wakes: bool,
}

/// Harness: the program that runs an agent.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Harness {
    Claude,
    Codex,
    Pi,
    External(Source),
}

impl Harness {
    const ALL: [Harness; 3] = [Self::Claude, Self::Codex, Self::Pi];

    pub fn rules(self) -> HarnessRules {
        match self {
            Harness::Codex => HarnessRules {
                binds_on_closing_hook: false,
                takes_snapshots: true,
                rescans_on_run_end: false,
                wakes: false,
            },
            Harness::Claude => HarnessRules {
                binds_on_closing_hook: true,
                takes_snapshots: false,
                rescans_on_run_end: true,
                wakes: true,
            },
            Harness::Pi | Harness::External(_) => HarnessRules {
                binds_on_closing_hook: true,
                takes_snapshots: false,
                rescans_on_run_end: false,
                wakes: false,
            },
        }
    }

    pub fn has_tool_runner(self) -> bool {
        matches!(self, Harness::Claude | Harness::Pi)
    }

    pub fn tool_runner(self, comm: &str, args: &[String]) -> Option<String> {
        if !SHELLS.contains(&comm) || args.get(1).map(String::as_str) != Some("-c") {
            return None;
        }
        let script = args.get(2)?;
        match self {
            Harness::Claude if script.contains("shell-snapshots/snapshot-") => {
                Some(crate::process::shell_command(args).unwrap_or_else(|| script.clone()))
            }
            Harness::Pi => Some(script.clone()),
            _ => None,
        }
    }

    pub fn still_live(self, key: crate::process::ProcessKey) -> bool {
        match self {
            Harness::Codex => crate::codex::recovery::live(key),
            other => crate::process::snapshot(key, &[]).is_some_and(|p| p.harness == other),
        }
    }

    pub fn process_name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Pi => "pi",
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
            other => other.process_name(),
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
    read_customs(&crate::config::providers_path())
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
