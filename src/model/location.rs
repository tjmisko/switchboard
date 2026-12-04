//! Where an agent can be reached on screen.

/// Location: where an agent can be reached on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Location {
    Tty(i32),
}

impl Location {
    pub fn tty(self) -> Option<i32> {
        match self {
            Location::Tty(tty) => Some(tty),
        }
    }
}
