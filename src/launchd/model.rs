use std::{fmt, path::PathBuf, sync::Arc};

use super::plist::PlistFile;

/// A launchd domain this tool reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Domain {
    System,
    Gui(u32),
    User(u32),
}

impl Domain {
    pub fn short(self) -> &'static str {
        match self {
            Self::System => "sys",
            Self::Gui(_) => "gui",
            Self::User(_) => "user",
        }
    }

    pub fn accepts(self, kind: JobKind) -> bool {
        (self == Self::System) == (kind == JobKind::Daemon)
    }
}

impl fmt::Display for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::System => f.write_str("system"),
            Self::Gui(uid) => write!(f, "gui/{uid}"),
            Self::User(uid) => write!(f, "user/{uid}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceId {
    pub domain: Domain,
    pub label: String,
}

/// The service target `launchctl` expects, such as `gui/501/com.example.job`.
impl fmt::Display for ServiceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.domain, self.label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Agent,
    Daemon,
}

/// Where a service's definition comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    UserAgent,
    GlobalAgent,
    GlobalDaemon,
    /// A plist outside the standard directories, usually inside an app bundle.
    Bundled,
    /// Registered at runtime, with no plist we can point to.
    Submitted,
    /// Protected by SIP. Always read-only.
    Apple,
}

impl Source {
    pub const ALL: [Self; 6] = [
        Self::UserAgent,
        Self::GlobalAgent,
        Self::GlobalDaemon,
        Self::Bundled,
        Self::Submitted,
        Self::Apple,
    ];

    pub fn describe(self) -> &'static str {
        match self {
            Self::UserAgent => "User agent",
            Self::GlobalAgent => "Global agent",
            Self::GlobalDaemon => "Global daemon",
            Self::Bundled => "App-bundled",
            Self::Submitted => "Submitted at runtime",
            Self::Apple => "Apple/System (read-only)",
        }
    }

    /// Noise that stays out of the list until the user asks for it.
    pub fn hidden_by_default(self) -> bool {
        matches!(self, Self::Apple | Self::Submitted)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastExit {
    Never,
    Code(i32),
    Signal(i32),
    /// A value we don't understand, kept verbatim.
    Unknown(String),
}

impl LastExit {
    pub fn is_failure(&self) -> bool {
        match self {
            Self::Code(code) => *code != 0,
            // SIGTERM is how launchd and `launchctl kill` ask a job to stop.
            Self::Signal(signal) => *signal != 15,
            Self::Never | Self::Unknown(_) => false,
        }
    }
}

/// Compact form for the list column.
impl fmt::Display for LastExit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Never | Self::Unknown(_) => f.write_str("-"),
            Self::Code(code) => write!(f, "{code}"),
            Self::Signal(signal) => write!(f, "s{signal}"),
        }
    }
}

/// One line of a domain's `services` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub label: String,
    pub pid: Option<u32>,
    pub last_exit: LastExit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Runtime {
    Loaded {
        pid: Option<u32>,
        last_exit: LastExit,
    },
    Unloaded,
    /// The domain couldn't be read, so we can't claim the job is unloaded.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Running,
    Failed,
    Stopped,
    Unloaded,
    Unknown,
}

impl State {
    pub fn describe(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Unloaded => "unloaded",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Service {
    pub id: ServiceId,
    pub source: Source,
    pub plist: Option<Arc<PlistFile>>,
    pub runtime: Runtime,
    pub disabled: bool,
    /// Whether `disabled` comes from launchd's override database, not the plist.
    pub overridden: bool,
    /// Other plists that declare the same label in the same domain.
    pub shadowed: Vec<PathBuf>,
}

impl Service {
    pub fn state(&self) -> State {
        match &self.runtime {
            Runtime::Loaded { pid: Some(_), .. } => State::Running,
            Runtime::Loaded { last_exit, .. } if last_exit.is_failure() => State::Failed,
            Runtime::Loaded { .. } => State::Stopped,
            Runtime::Unloaded => State::Unloaded,
            Runtime::Unknown => State::Unknown,
        }
    }

    pub fn pid(&self) -> Option<u32> {
        match self.runtime {
            Runtime::Loaded { pid, .. } => pid,
            _ => None,
        }
    }

    pub fn last_exit(&self) -> Option<&LastExit> {
        match &self.runtime {
            Runtime::Loaded { last_exit, .. } => Some(last_exit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    pub services: Vec<Service>,
    /// Problems that made the snapshot incomplete.
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn being_asked_to_stop_is_not_a_failure() {
        assert!(!LastExit::Signal(15).is_failure());
        for signal in [6, 9, 11] {
            assert!(LastExit::Signal(signal).is_failure(), "signal {signal}");
        }
        assert!(LastExit::Code(1).is_failure());
        assert!(!LastExit::Code(0).is_failure());
    }
}
