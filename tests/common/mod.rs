//! A launchd backed by captured, scrubbed output. Nothing here runs
//! `launchctl`, so no test can touch a real service.
#![allow(dead_code)]

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use launchctl_tui::launchd::{
    backend::Launchd,
    discovery::Root,
    launchctl::{ChangeError, Invocation, LaunchctlError, Runner},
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
    pub calls: Arc<Mutex<Vec<String>>>,
    /// Every command that would have changed something, exactly as typed.
    pub changes: Arc<Mutex<Vec<String>>>,
    /// `sudo` has no cached password.
    pub password: bool,
    /// Commands containing the first text fail with the second.
    pub refuses: Option<(&'static str, &'static str)>,
    /// How many more times an unloaded job still shows up.
    pub lingers: AtomicUsize,
}

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!("../fixtures/launchctl/", $name, ".txt"))
    };
}

impl Fake {
    fn unloaded(&self, target: &str) -> bool {
        self.lingers.load(Ordering::SeqCst) == 0
            && self
                .changes
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.ends_with(&format!("bootout {target}")))
    }
}

impl Runner for Fake {
    async fn change(&self, command: &Invocation, may_prompt: bool) -> Result<(), ChangeError> {
        if command.root && self.password && !may_prompt {
            return Err(ChangeError::NeedsPassword);
        }
        let text = command.to_string();
        self.changes.lock().unwrap().push(text.clone());
        match self.refuses {
            Some((what, why)) if text.contains(what) => Err(ChangeError::Failed(why.into())),
            _ => Ok(()),
        }
    }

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
        if args[0] == "print" && self.unloaded(args[1]) {
            return Err(failed("Could not find service"));
        }
        {
            // The lock also keeps two calls from counting down at once.
            let changes = self.changes.lock().unwrap();
            if changes.iter().any(|c| c.contains("bootout"))
                && self.lingers.load(Ordering::SeqCst) > 0
            {
                self.lingers.fetch_sub(1, Ordering::SeqCst);
            }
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
