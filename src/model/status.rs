//! What an agent is doing, and the tone each status is shown in.

/// Status: what an agent is doing.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Unknown = 0,
    Working = 1,
    Idle = 2,
    Permission = 3,
    Delegating = 4,
    Suspended = 5,
    Limited = 6,
    Waiting = 7,
    Scheduled = 8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tone {
    Working,
    Idle,
    Attention,
    Muted,
}

impl Tone {
    pub fn class(self) -> &'static str {
        match self {
            Tone::Working => "working",
            Tone::Idle => "idle",
            Tone::Attention => "permission",
            Tone::Muted => "unknown",
        }
    }

    pub fn colour(self) -> &'static str {
        match self {
            Tone::Working => "#a6e3a1",
            Tone::Idle => "#f9e2af",
            Tone::Attention => "#f38ba8",
            Tone::Muted => "#9399b2",
        }
    }
}

impl Status {
    pub const ALL: [Status; 9] = [
        Status::Unknown,
        Status::Working,
        Status::Idle,
        Status::Permission,
        Status::Delegating,
        Status::Suspended,
        Status::Limited,
        Status::Waiting,
        Status::Scheduled,
    ];

    pub fn from_u8(number: u8) -> Status {
        match number {
            1 => Status::Working,
            2 => Status::Idle,
            3 => Status::Permission,
            4 => Status::Delegating,
            5 => Status::Suspended,
            6 => Status::Limited,
            7 => Status::Waiting,
            8 => Status::Scheduled,
            _ => Status::Unknown,
        }
    }

    pub fn from_json(value: &serde_json::Value) -> Status {
        value
            .as_u64()
            .and_then(|number| u8::try_from(number).ok())
            .map_or(Status::Unknown, Status::from_u8)
    }

    pub fn from_name(name: &str) -> Status {
        Status::ALL
            .into_iter()
            .find(|status| status.name() == name)
            .unwrap_or(Status::Unknown)
    }

    pub fn name(self) -> &'static str {
        match self {
            Status::Unknown => "unknown",
            Status::Working => "working",
            Status::Idle => "idle",
            Status::Permission => "permission",
            Status::Delegating => "delegating",
            Status::Suspended => "suspended",
            Status::Limited => "limited",
            Status::Waiting => "waiting",
            Status::Scheduled => "scheduled",
        }
    }

    pub fn tone(self) -> Tone {
        match self {
            Status::Working | Status::Delegating | Status::Waiting => Tone::Working,
            Status::Idle | Status::Scheduled | Status::Limited => Tone::Idle,
            Status::Permission => Tone::Attention,
            Status::Unknown | Status::Suspended => Tone::Muted,
        }
    }

    pub fn colour(self) -> &'static str {
        self.tone().colour()
    }

    pub fn is_working(self) -> bool {
        self.tone() == Tone::Working
    }
}
