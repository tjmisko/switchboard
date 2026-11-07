use std::str::FromStr;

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

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Harness {
    Claude,
    Codex,
    Pi,
    External(Source),
}

impl Harness {
    const ALL: [Harness; 3] = [Self::Claude, Self::Codex, Self::Pi];

    pub fn process_name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Pi => "pi",
            Harness::External(_) => "external",
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Harness::External(source) => source.as_str(),
            other => other.process_name(),
        }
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
