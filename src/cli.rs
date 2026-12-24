use clap::{Parser, ValueEnum};

use crate::launchd::model::{Domain, Service, State};

/// Browse macOS launchd services.
#[derive(Debug, Clone, Default, Parser)]
#[command(version)]
pub struct Cli {
    /// Also show Apple services and jobs submitted at runtime
    #[arg(long)]
    pub all: bool,

    /// Only the system domain (daemons)
    #[arg(long, conflicts_with = "user")]
    pub system: bool,

    /// Only your own domains (agents)
    #[arg(long)]
    pub user: bool,

    /// Only services matching any of these, e.g. --filter failed,disabled
    #[arg(long, value_enum, value_delimiter = ',')]
    pub filter: Vec<Filter>,
}

impl Cli {
    pub fn domains(&self, uid: u32) -> Vec<Domain> {
        let mut domains = Vec::new();
        if !self.system {
            domains.extend([Domain::Gui(uid), Domain::User(uid)]);
        }
        if !self.user {
            domains.push(Domain::System);
        }
        domains
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Filter {
    Running,
    Stopped,
    Failed,
    Unloaded,
    Disabled,
}

impl Filter {
    pub const ALL: [Self; 5] = [
        Self::Running,
        Self::Stopped,
        Self::Failed,
        Self::Unloaded,
        Self::Disabled,
    ];

    pub fn matches(self, service: &Service) -> bool {
        match self {
            Self::Running => service.state() == State::Running,
            Self::Stopped => service.state() == State::Stopped,
            Self::Failed => service.state() == State::Failed,
            Self::Unloaded => service.state() == State::Unloaded,
            Self::Disabled => service.disabled,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Unloaded => "unloaded",
            Self::Disabled => "disabled",
        }
    }
}
