//! Joins runtime jobs, disabled overrides and plists into one service list.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use super::{
    model::{Domain, Job, JobKind, Runtime, Service, ServiceId, Source},
    plist::PlistFile,
};

#[derive(Debug, Clone)]
pub struct DomainState {
    pub domain: Domain,
    /// `None` when the domain couldn't be read.
    pub jobs: Option<Vec<Job>>,
    pub disabled: HashMap<String, bool>,
}

/// Where launchd says a loaded job came from.
#[derive(Debug, Clone)]
pub struct Origin {
    pub path: String,
    pub source: Source,
    /// Set when the path is a plist outside the standard directories.
    pub plist: Option<Arc<PlistFile>>,
}

pub struct Index<'a> {
    by_label: HashMap<String, Vec<&'a Arc<PlistFile>>>,
}

impl<'a> Index<'a> {
    pub fn new(plists: &'a [Arc<PlistFile>]) -> Self {
        let mut by_label: HashMap<String, Vec<_>> = HashMap::new();
        for plist in plists {
            by_label.entry(plist.label()).or_default().push(plist);
        }
        Self { by_label }
    }

    fn candidates(&self, domain: Domain, label: &str) -> Vec<&'a Arc<PlistFile>> {
        self.by_label
            .get(label)
            .into_iter()
            .flatten()
            .filter(|plist| domain.accepts(plist.kind))
            .copied()
            .collect()
    }

    /// Loaded jobs whose label doesn't identify exactly one plist. launchd has
    /// to be asked where each of these came from.
    pub fn ambiguous(&self, domains: &[DomainState]) -> Vec<ServiceId> {
        domains
            .iter()
            .flat_map(|state| {
                state.jobs.iter().flatten().map(|job| ServiceId {
                    domain: state.domain,
                    label: job.label.clone(),
                })
            })
            .filter(|id| self.candidates(id.domain, &id.label).len() != 1)
            .collect()
    }
}

pub fn merge(
    domains: &[DomainState],
    plists: &[Arc<PlistFile>],
    index: &Index,
    origins: &HashMap<ServiceId, Origin>,
) -> Vec<Service> {
    let mut services = Vec::new();
    let mut positions: HashMap<ServiceId, usize> = HashMap::new();
    let mut used = HashSet::new();

    for state in domains {
        for job in state.jobs.iter().flatten() {
            let id = ServiceId {
                domain: state.domain,
                label: job.label.clone(),
            };
            if positions.contains_key(&id) {
                continue;
            }
            let candidates = index.candidates(id.domain, &id.label);
            let origin = origins.get(&id);
            let plist = match origin {
                Some(origin) => candidates
                    .iter()
                    .find(|plist| plist.path.as_os_str() == origin.path.as_str())
                    .map(|plist| Arc::clone(plist))
                    .or_else(|| origin.plist.clone()),
                None => candidates.first().map(|plist| Arc::clone(plist)),
            };
            if let Some(plist) = &plist {
                used.insert(plist.path.clone());
            }
            let source = plist
                .as_ref()
                .map(|plist| plist.source)
                .or(origin.map(|origin| origin.source))
                .unwrap_or(Source::Submitted);
            let runtime = Runtime::Loaded {
                pid: job.pid,
                last_exit: job.last_exit.clone(),
            };
            positions.insert(id.clone(), services.len());
            services.push(service(id, source, plist, runtime, state));
        }
    }

    for plist in plists {
        if used.contains(&plist.path) {
            continue;
        }
        let Some(state) = home_domain(plist, domains) else {
            continue;
        };
        let id = ServiceId {
            domain: state.domain,
            label: plist.label(),
        };
        if let Some(&position) = positions.get(&id) {
            services[position].shadowed.push(plist.path.clone());
            continue;
        }
        let runtime = match state.jobs {
            Some(_) => Runtime::Unloaded,
            None => Runtime::Unknown,
        };
        positions.insert(id.clone(), services.len());
        services.push(service(
            id,
            plist.source,
            Some(plist.clone()),
            runtime,
            state,
        ));
    }

    services.sort_by_cached_key(|s| (s.id.label.to_lowercase(), s.id.domain));
    services
}

fn service(
    id: ServiceId,
    source: Source,
    plist: Option<Arc<PlistFile>>,
    runtime: Runtime,
    state: &DomainState,
) -> Service {
    let overridden = state.disabled.get(&id.label).copied();
    let default = plist
        .as_ref()
        .and_then(|plist| plist.info.as_ref().ok()?.disabled)
        .unwrap_or(false);
    Service {
        id,
        source,
        plist,
        runtime,
        disabled: overridden.unwrap_or(default),
        overridden: overridden.is_some(),
        shadowed: Vec::new(),
    }
}

/// The domain an unloaded plist would be bootstrapped into.
fn home_domain<'a>(plist: &PlistFile, domains: &'a [DomainState]) -> Option<&'a DomainState> {
    let background = plist.info.as_ref().is_ok_and(|info| {
        let has = |kind: &str| info.session_types.iter().any(|t| t == kind);
        has("Background") && !has("Aqua")
    });
    domains.iter().find(|state| match state.domain {
        Domain::System => plist.kind == JobKind::Daemon,
        Domain::Gui(_) => plist.kind == JobKind::Agent && !background,
        Domain::User(_) => plist.kind == JobKind::Agent && background,
    })
}
