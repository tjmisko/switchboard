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
}

impl Status {
    pub const ALL: [Status; 7] = [
        Status::Unknown,
        Status::Working,
        Status::Idle,
        Status::Permission,
        Status::Delegating,
        Status::Suspended,
        Status::Limited,
    ];

    pub fn from_u8(number: u8) -> Status {
        match number {
            1 => Status::Working,
            2 => Status::Idle,
            3 => Status::Permission,
            4 => Status::Delegating,
            5 => Status::Suspended,
            6 => Status::Limited,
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
        }
    }

    pub fn colour(self) -> &'static str {
        match self {
            Status::Working | Status::Delegating => "#a6e3a1",
            Status::Idle => "#f9e2af",
            Status::Permission => "#f38ba8",
            Status::Limited => "#fab387",
            Status::Unknown | Status::Suspended => "#9399b2",
        }
    }

    pub fn is_working(self) -> bool {
        matches!(self, Status::Working | Status::Delegating)
    }
}
