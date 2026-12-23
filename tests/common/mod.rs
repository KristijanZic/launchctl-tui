//! A launchd backed by captured, scrubbed output. Nothing here runs
//! `launchctl`, so no test can touch a real service.
#![allow(dead_code)]

use std::{path::PathBuf, sync::Mutex};

use launchctl_tui::launchd::{
    backend::Launchd,
    discovery::Root,
    launchctl::{LaunchctlError, Runner},
    model::{Domain, JobKind, Service, Snapshot, Source},
};

pub const DOMAINS: [Domain; 3] = [Domain::Gui(501), Domain::User(501), Domain::System];

pub fn plists() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/plists")
}

pub fn roots() -> Vec<Root> {
    [
        ("user-agents", JobKind::Agent, Source::UserAgent),
        ("global-agents", JobKind::Agent, Source::GlobalAgent),
        ("daemons", JobKind::Daemon, Source::GlobalDaemon),
        ("system-agents", JobKind::Agent, Source::Apple),
        ("system-daemons", JobKind::Daemon, Source::Apple),
    ]
    .into_iter()
    .map(|(name, kind, source)| Root {
        path: plists().join(name),
        kind,
        source,
    })
    .collect()
}

#[derive(Default)]
pub struct Fake {
    /// A target that fails, as `gui/501` does when nobody is logged in.
    pub broken: Option<&'static str>,
    pub calls: std::sync::Arc<Mutex<Vec<String>>>,
}

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../fixtures/launchctl/", $name, ".txt"))
    };
}

impl Runner for Fake {
    async fn run(&self, args: &[&str]) -> Result<String, LaunchctlError> {
        let command = args.join(" ");
        self.calls.lock().unwrap().push(command.clone());
        let failed = |message: &str| LaunchctlError::Failed {
            command: command.clone(),
            message: message.into(),
        };
        if self.broken.is_some() && self.broken == args.get(1).copied() {
            return Err(failed("Could not find domain"));
        }
        let text = match command.as_str() {
            "print gui/501" => fixture!("gui"),
            "print user/501" => fixture!("user"),
            "print system" => fixture!("system"),
            "print-disabled gui/501" => fixture!("gui-disabled"),
            "print-disabled user/501" => fixture!("user-disabled"),
            "print-disabled system" => fixture!("system-disabled"),
            "print gui/501/com.example.hotkeys" => fixture!("service-hotkeys"),
            "print gui/501/com.example.bundled" => fixture!("service-bundled"),
            "print gui/501/com.example.twice" => fixture!("service-twice"),
            "print gui/501/application.com.example.App.1.2" => fixture!("service-app"),
            _ => return Err(failed("Could not find service")),
        };
        Ok(text.replace("@ROOT@", plists().to_str().unwrap()))
    }
}

pub fn launchd(fake: Fake) -> Launchd<Fake> {
    Launchd::new(fake, DOMAINS.to_vec(), roots())
}

pub async fn snapshot() -> Snapshot {
    launchd(Fake::default()).snapshot().await
}

pub fn find<'a>(snapshot: &'a Snapshot, target: &str) -> &'a Service {
    snapshot
        .services
        .iter()
        .find(|service| service.id.to_string() == target)
        .unwrap_or_else(|| panic!("{target} is missing"))
}
