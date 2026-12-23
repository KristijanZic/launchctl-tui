use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use super::{
    model::{JobKind, Source},
    plist::PlistFile,
};

/// A directory launchd loads plists from.
#[derive(Debug, Clone)]
pub struct Root {
    pub path: PathBuf,
    pub kind: JobKind,
    pub source: Source,
}

/// The standard directories, in the order that wins when labels collide.
pub fn standard_roots(home: &Path) -> Vec<Root> {
    let root = |path: PathBuf, kind, source| Root { path, kind, source };
    vec![
        root(
            home.join("Library/LaunchAgents"),
            JobKind::Agent,
            Source::UserAgent,
        ),
        root(
            "/Library/LaunchAgents".into(),
            JobKind::Agent,
            Source::GlobalAgent,
        ),
        root(
            "/Library/LaunchDaemons".into(),
            JobKind::Daemon,
            Source::GlobalDaemon,
        ),
        root(
            "/System/Library/LaunchAgents".into(),
            JobKind::Agent,
            Source::Apple,
        ),
        root(
            "/System/Library/LaunchDaemons".into(),
            JobKind::Daemon,
            Source::Apple,
        ),
    ]
}

/// Classify the `path` launchd reports for a job.
pub fn classify(path: &str, roots: &[Root]) -> Source {
    let path = Path::new(path);
    if let Some(root) = roots
        .iter()
        .find(|root| path.parent() == Some(root.path.as_path()))
    {
        root.source
    } else if path.starts_with("/System") || path.starts_with("/Library/Apple") {
        Source::Apple
    } else if path.is_absolute() && path.extension().is_some_and(|ext| ext == "plist") {
        Source::Bundled
    } else {
        Source::Submitted
    }
}

/// Modification time and size: enough to notice an edit.
type Stamp = Option<(SystemTime, u64)>;

/// Parsed plists, re-read only when a file changes.
#[derive(Debug, Default)]
pub struct PlistCache {
    entries: HashMap<PathBuf, (Stamp, Arc<PlistFile>)>,
}

impl PlistCache {
    /// Load every plist in `roots`. Blocking; call it off the async threads.
    pub fn scan(&mut self, roots: &[Root]) -> (Vec<Arc<PlistFile>>, Vec<String>) {
        let mut files = Vec::new();
        let mut warnings = Vec::new();
        for root in roots {
            let paths = match list(&root.path) {
                Ok(paths) => paths,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    warnings.push(format!("{}: {e}", root.path.display()));
                    continue;
                }
            };
            files.extend(
                paths
                    .iter()
                    .map(|path| self.load(path, root.kind, root.source)),
            );
        }
        let kept: std::collections::HashSet<&Path> =
            files.iter().map(|file| file.path.as_path()).collect();
        self.entries.retain(|path, _| kept.contains(path.as_path()));
        (files, warnings)
    }

    fn load(&mut self, path: &Path, kind: JobKind, source: Source) -> Arc<PlistFile> {
        let stamp = fs::metadata(path)
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        if let Some((cached, file)) = self.entries.get(path)
            && *cached == stamp
        {
            return file.clone();
        }
        let file = Arc::new(PlistFile::load(path, kind, source));
        self.entries.insert(path.to_owned(), (stamp, file.clone()));
        file
    }
}

fn list(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "plist") {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}
