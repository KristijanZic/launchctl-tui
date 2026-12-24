use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use futures::{StreamExt, future::join_all, stream};

use super::{
    actions::{Job, Step},
    discovery::{PlistCache, Root, classify},
    draft::SaveError,
    launchctl::{ChangeError, LaunchctlError, Runner},
    merge::{DomainState, Index, Origin, merge},
    model::{Domain, JobKind, ServiceId, Snapshot, Source},
    parse::{self, Inspection},
    plist::PlistFile,
};

/// How many `launchctl print <service>` calls may run at once.
const LOOKUPS: usize = 8;

/// How long a job may take to disappear after `bootout`.
const BOOTOUT_POLL: Duration = Duration::from_millis(100);
const BOOTOUT_POLLS: usize = 100;

/// Why a [`Job`] stopped. `job.done` says how far it got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobError {
    /// Run it again with the terminal available for a password.
    NeedsPassword,
    /// The plist changed on disk while it was being edited.
    Conflict,
    Failed(String),
}

impl From<ChangeError> for JobError {
    fn from(error: ChangeError) -> Self {
        match error {
            ChangeError::NeedsPassword => Self::NeedsPassword,
            ChangeError::Failed(message) => Self::Failed(message),
        }
    }
}

/// Read access to launchd, over any [`Runner`].
pub struct Launchd<R> {
    runner: R,
    domains: Vec<Domain>,
    roots: Arc<Vec<Root>>,
    plists: Arc<Mutex<PlistCache>>,
    origins: Mutex<HashMap<ServiceId, Origin>>,
}

impl<R: Runner> Launchd<R> {
    /// Read `domains`, plus the plists in `roots` that belong to them.
    pub fn new(runner: R, domains: Vec<Domain>, mut roots: Vec<Root>) -> Self {
        roots.retain(|root| domains.iter().any(|domain| domain.accepts(root.kind)));
        Self {
            runner,
            domains,
            roots: Arc::new(roots),
            plists: Arc::default(),
            origins: Mutex::default(),
        }
    }

    /// Forget where loaded jobs came from, so the next snapshot asks again.
    pub fn forget_origins(&self) {
        lock(&self.origins).clear();
    }

    pub async fn snapshot(&self) -> Snapshot {
        let (domains, scan) = tokio::join!(
            join_all(self.domains.iter().map(|&domain| self.read_domain(domain))),
            self.scan_plists(),
        );
        let (plists, mut warnings) = scan;
        let mut states = Vec::new();
        for (state, problems) in domains {
            states.push(state);
            warnings.extend(problems);
        }
        let index = Index::new(&plists);
        let origins = self.origins(index.ambiguous(&states)).await;
        Snapshot {
            services: merge(&states, &plists, &index, &origins),
            warnings,
        }
    }

    /// Details for one loaded service.
    pub async fn inspect(&self, id: &ServiceId) -> Result<Inspection, LaunchctlError> {
        let text = self.runner.run(&["print", &id.to_string()]).await?;
        Ok(parse::service(&text))
    }

    /// Carry out the rest of a job. See [`Runner::change`] for `may_prompt`.
    pub async fn perform(&self, job: &mut Job, may_prompt: bool) -> Result<(), JobError> {
        while let Some(step) = job.steps.get(job.done) {
            match step {
                Step::Run(command) => self.runner.change(command, may_prompt).await?,
                Step::Bootout { command, id } => {
                    match self.runner.change(command, may_prompt).await {
                        // It is on its way out, and the wait will tell.
                        Err(ChangeError::Failed(message))
                            if message.contains("36: Operation now in progress") => {}
                        result => result?,
                    }
                    self.wait_until_gone(id).await?;
                }
                Step::Save { draft, overwrite } => {
                    let draft = draft.clone();
                    let overwrite = *overwrite;
                    let commands = tokio::task::spawn_blocking(move || draft.save(overwrite))
                        .await
                        .map_err(|e| JobError::Failed(e.to_string()))?
                        .map_err(|e| match e {
                            SaveError::Conflict => JobError::Conflict,
                            SaveError::Failed(message) => JobError::Failed(message),
                        })?;
                    for command in &commands {
                        self.runner.change(command, may_prompt).await?;
                    }
                }
            }
            job.done += 1;
        }
        Ok(())
    }

    async fn wait_until_gone(&self, id: &ServiceId) -> Result<(), JobError> {
        for _ in 0..BOOTOUT_POLLS {
            match self.runner.run(&["print", &id.to_string()]).await {
                // launchd answered, and it doesn't know the job.
                Err(LaunchctlError::Failed { .. }) => return Ok(()),
                Ok(_) | Err(LaunchctlError::TimedOut { .. }) => {}
            }
            tokio::time::sleep(BOOTOUT_POLL).await;
        }
        Err(JobError::Failed(format!(
            "{} is still shutting down; try again in a moment",
            id.label
        )))
    }

    async fn read_domain(&self, domain: Domain) -> (DomainState, Vec<String>) {
        let target = domain.to_string();
        let print_args = ["print", target.as_str()];
        let disabled_args = ["print-disabled", target.as_str()];
        let (print, disabled) = tokio::join!(
            self.runner.run(&print_args),
            self.runner.run(&disabled_args)
        );
        let mut warnings = Vec::new();
        let jobs = understood(print, parse::domain_jobs, "print", &target, &mut warnings);
        let disabled = understood(
            disabled,
            parse::disabled_overrides,
            "print-disabled",
            &target,
            &mut warnings,
        );
        let state = DomainState {
            domain,
            jobs,
            disabled: disabled.unwrap_or_default(),
        };
        (state, warnings)
    }

    async fn scan_plists(&self) -> (Vec<Arc<PlistFile>>, Vec<String>) {
        let cache = self.plists.clone();
        let roots = self.roots.clone();
        tokio::task::spawn_blocking(move || lock(&cache).scan(&roots))
            .await
            .unwrap_or_else(|e| (Vec::new(), vec![format!("reading plists: {e}")]))
    }

    /// Look up `wanted` jobs, reusing earlier answers while a job stays loaded.
    async fn origins(&self, wanted: Vec<ServiceId>) -> HashMap<ServiceId, Origin> {
        let missing: Vec<ServiceId> = {
            let mut known = lock(&self.origins);
            let current: HashSet<&ServiceId> = wanted.iter().collect();
            known.retain(|id, _| current.contains(id));
            wanted
                .iter()
                .filter(|id| !known.contains_key(id))
                .cloned()
                .collect()
        };
        let found: Vec<(ServiceId, Origin)> = stream::iter(missing)
            .map(|id| async move {
                // Short-lived jobs can vanish between listing and lookup.
                let path = self.inspect(&id).await.ok()?.path?;
                let origin = self.origin(path, id.domain);
                Some((id, origin))
            })
            .buffer_unordered(LOOKUPS)
            .filter_map(|found| async { found })
            .collect()
            .await;
        let mut known = lock(&self.origins);
        known.extend(found);
        known.clone()
    }

    fn origin(&self, path: String, domain: Domain) -> Origin {
        let source = classify(&path, &self.roots);
        let kind = match domain {
            Domain::System => JobKind::Daemon,
            _ => JobKind::Agent,
        };
        let is_plist = source != Source::Submitted && path.ends_with(".plist");
        let plist = is_plist.then(|| Arc::new(PlistFile::load(Path::new(&path), kind, source)));
        Origin {
            path,
            source,
            plist,
        }
    }
}

/// Parse a command's output, turning either kind of failure into a warning.
fn understood<T>(
    output: Result<String, LaunchctlError>,
    parse: impl Fn(&str) -> Option<T>,
    command: &str,
    target: &str,
    warnings: &mut Vec<String>,
) -> Option<T> {
    match output {
        Ok(text) => {
            let parsed = parse(&text);
            if parsed.is_none() {
                warnings.push(format!("launchctl {command} {target}: unexpected output"));
            }
            parsed
        }
        Err(e) => {
            warnings.push(e.to_string());
            None
        }
    }
}

/// These mutexes guard plain caches, so a panic elsewhere can't corrupt them.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
