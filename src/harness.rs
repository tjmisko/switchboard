use std::str::FromStr;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Harness {
    Claude,
    Codex,
    Pi,
}

impl Harness {
    const ALL: [Harness; 3] = [Self::Claude, Self::Codex, Self::Pi];

    pub fn process_name(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Pi => "pi",
        }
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
