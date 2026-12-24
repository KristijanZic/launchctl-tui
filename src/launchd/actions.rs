//! What can be done to a service, and the exact commands that do it.

use std::{fmt, sync::Arc};

use super::{
    draft::Draft,
    launchctl::Invocation,
    model::{Domain, Service, ServiceId, Source, State},
    plist::KeepAlive,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Kill,
    Restart,
    Load,
    Unload,
    Reload,
    Enable,
    Disable,
}

/// One step of a [`Job`].
#[derive(Debug, Clone)]
pub enum Step {
    Run(Invocation),
    /// Remove a job and wait until launchd has really let go of it, because
    /// `bootout` can return while the job is still shutting down.
    Bootout {
        command: Invocation,
        id: ServiceId,
    },
    Save {
        draft: Arc<Draft>,
        /// Replace the file even if someone else changed it meanwhile.
        overwrite: bool,
    },
}

/// Steps that run in order, stopping at the first failure.
#[derive(Debug, Clone)]
pub struct Job {
    /// Such as "Restart com.example.job".
    pub title: String,
    pub steps: Vec<Step>,
    /// Steps already finished, so a job can resume after asking for a password.
    pub done: usize,
}

/// An action that is possible right now.
#[derive(Debug, Clone)]
pub struct Plan {
    pub job: Job,
    /// Ask first: it interrupts something, or it changes the whole system.
    pub confirm: bool,
    /// Consequences that aren't obvious.
    pub notes: Vec<String>,
}

impl Action {
    pub const ALL: [Self; 9] = [
        Self::Start,
        Self::Stop,
        Self::Kill,
        Self::Restart,
        Self::Load,
        Self::Unload,
        Self::Reload,
        Self::Enable,
        Self::Disable,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::Stop => "Stop",
            Self::Kill => "Kill",
            Self::Restart => "Restart",
            Self::Load => "Load",
            Self::Unload => "Unload",
            Self::Reload => "Reload",
            Self::Enable => "Enable",
            Self::Disable => "Disable",
        }
    }

    /// Work out how to do this, or why it can't be done.
    pub fn plan(self, service: &Service) -> Result<Plan, String> {
        self.check(service)?;
        let id = &service.id;
        let root = id.domain == Domain::System;
        let target = id.to_string();
        let launchctl = |args: &[&str]| Invocation::launchctl(args, root);
        let run = |args: &[&str]| Step::Run(launchctl(args));
        let load = || {
            let path = service.plist.as_ref().map(|plist| &plist.path);
            let path = path.ok_or("there is no plist to load")?;
            let path = path.to_str().ok_or("the plist's path isn't valid UTF-8")?;
            Ok::<_, String>(run(&["bootstrap", &id.domain.to_string(), path]))
        };
        let bootout = || Step::Bootout {
            command: launchctl(&["bootout", &target]),
            id: id.clone(),
        };
        let keep_alive = service
            .plist
            .as_ref()
            .and_then(|plist| plist.info.as_ref().ok())
            .is_some_and(|info| info.keep_alive != KeepAlive::No);

        let mut notes = Vec::new();
        let steps = match self {
            Self::Start => vec![run(&["kickstart", &target])],
            Self::Restart => vec![run(&["kickstart", "-k", &target])],
            Self::Stop | Self::Kill => {
                if keep_alive {
                    notes.push(
                        "It sets KeepAlive, so launchd may start it again. Unload it to keep it stopped."
                            .into(),
                    );
                }
                let signal = if self == Self::Stop {
                    "SIGTERM"
                } else {
                    "SIGKILL"
                };
                vec![run(&["kill", signal, &target])]
            }
            Self::Load if service.disabled => {
                notes.push("It is disabled, so it has to be enabled first.".into());
                vec![run(&["enable", &target]), load()?]
            }
            Self::Load => vec![load()?],
            Self::Unload => {
                if !service.disabled {
                    notes.push("It will load again at the next login or restart.".into());
                }
                vec![bootout()]
            }
            Self::Reload => vec![bootout(), load()?],
            Self::Enable => vec![run(&["enable", &target])],
            Self::Disable => {
                if service.last_exit().is_some() {
                    notes.push("It stays loaded for now. This stops it from loading again.".into());
                }
                vec![run(&["disable", &target])]
            }
        };
        let interrupts = matches!(
            self,
            Self::Stop | Self::Kill | Self::Restart | Self::Unload | Self::Reload | Self::Disable
        );
        Ok(Plan {
            // More than one command deserves a look, as when loading enables.
            confirm: root || interrupts || steps.len() > 1,
            job: Job {
                title: format!("{} {}", self.name(), id.label),
                steps,
                done: 0,
            },
            notes,
        })
    }

    fn check(self, service: &Service) -> Result<(), String> {
        check_unlocked(service)?;
        let state = service.state();
        if state == State::Unknown {
            return Err("launchd couldn't be read, so its state is unknown".into());
        }
        let loaded = state != State::Unloaded;
        let refuse = |reason: &str| Err(reason.to_owned());
        if service.source == Source::Submitted && !matches!(self, Self::Stop | Self::Kill) {
            return refuse("it is managed by the app that submitted it");
        }
        match self {
            Self::Start if state == State::Running => refuse("it is already running"),
            Self::Stop | Self::Kill if state != State::Running => refuse("it isn't running"),
            Self::Start | Self::Restart | Self::Unload | Self::Reload if !loaded => {
                refuse("it isn't loaded")
            }
            Self::Load if loaded => refuse("it is already loaded"),
            Self::Reload if service.disabled => {
                refuse("it is disabled, so it couldn't be loaded again")
            }
            Self::Load | Self::Reload => match service.plist.as_ref().map(|plist| &plist.info) {
                None => refuse("there is no plist to load"),
                Some(Err(error)) => Err(format!("its plist isn't usable: {error}")),
                Some(Ok(_)) => Ok(()),
            },
            Self::Enable if !service.disabled => refuse("it is already enabled"),
            Self::Disable if service.disabled => refuse("it is already disabled"),
            _ => Ok(()),
        }
    }
}

/// The steps that make launchd pick up a changed plist, if the job is loaded
/// and could be loaded again.
pub fn reload_after_edit(service: &Service) -> Option<Vec<Step>> {
    if service.last_exit().is_none() || service.disabled {
        return None;
    }
    let root = service.id.domain == Domain::System;
    let target = service.id.to_string();
    let domain = service.id.domain.to_string();
    let path = service.plist.as_ref()?.path.to_str()?;
    Some(vec![
        Step::Bootout {
            command: Invocation::launchctl(&["bootout", &target], root),
            id: service.id.clone(),
        },
        Step::Run(Invocation::launchctl(&["bootstrap", &domain, path], root)),
    ])
}

/// Whether the service's plist may be edited, or why not.
pub fn check_edit(service: &Service) -> Result<(), String> {
    check_unlocked(service)?;
    match service.source {
        Source::Bundled => {
            Err("it is part of an app, and editing it would break the app's signature".into())
        }
        _ if service.plist.is_none() => Err("it has no plist".into()),
        _ => Ok(()),
    }
}

fn check_unlocked(service: &Service) -> Result<(), String> {
    if service.source == Source::Apple {
        return Err("it is part of macOS and protected by SIP".into());
    }
    Ok(())
}

/// Commands as the user would type them, for showing before they run.
impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Run(command) | Self::Bootout { command, .. } => command.fmt(f),
            Self::Save { draft, .. } => write!(f, "save {}", draft.path().display()),
        }
    }
}
