//! Reading a service's logs: files it writes to, and the unified log.

mod ansi;
mod file;
mod unified;

use std::{path::PathBuf, time::Duration};

use tokio::{
    sync::{mpsc, watch},
    time::sleep,
};

use super::{model::Service, parse::Inspection};

pub use ansi::{Color, Style, StyledText};
pub use file::Tail;
pub use unified::parse_event;

/// Lines kept in memory for one service.
pub const MAX_LINES: usize = 10_000;

/// Wait this long before starting, so scrolling past services starts nothing.
const SETTLE: Duration = Duration::from_millis(150);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Level {
    #[default]
    Normal,
    Quiet,
    Error,
    /// A remark from us, not from the service.
    Marker,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogLine {
    /// Local time of day. `None` for files and continuation lines.
    pub time: Option<String>,
    pub level: Level,
    pub text: StyledText,
}

impl LogLine {
    fn marker(text: impl Into<String>) -> Self {
        Self {
            level: Level::Marker,
            text: StyledText::plain(text),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogTarget {
    File(PathBuf),
    /// An `NSPredicate` for `/usr/bin/log`.
    Unified(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogEvent {
    /// New lines, oldest first.
    Lines(Vec<LogLine>),
    /// Existing content has been read; later lines are live.
    CaughtUp,
    /// Why there is nothing to read, or why reading stopped.
    Problem(String),
}

/// What to follow. The generation ties each event to the request behind it,
/// so events from an earlier service can be told apart and dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogRequest {
    pub generation: u64,
    pub target: Option<LogTarget>,
}

/// The logs a service has, best first: `(name, target)`.
pub fn targets(service: &Service, live: Option<&Inspection>) -> Vec<(&'static str, LogTarget)> {
    let info = service
        .plist
        .as_ref()
        .and_then(|plist| plist.info.as_ref().ok());
    let stdout = info
        .and_then(|info| info.stdout.clone())
        .or_else(|| live?.stdout.clone());
    let stderr = info
        .and_then(|info| info.stderr.clone())
        .or_else(|| live?.stderr.clone());
    let file = |path: String| LogTarget::File(path.into());
    let mut targets = match (stdout, stderr) {
        (Some(out), Some(err)) if out == err => vec![("stdout+stderr", file(out))],
        (out, err) => out
            .map(|path| ("stdout", file(path)))
            .into_iter()
            .chain(err.map(|path| ("stderr", file(path))))
            .collect(),
    };
    let program = info
        .and_then(|info| {
            info.program
                .as_deref()
                .or(info.arguments.first().map(String::as_str))
        })
        .or_else(|| live?.program.as_deref());
    targets.push((
        "unified",
        LogTarget::Unified(unified::predicate(
            &service.id.label,
            service.pid(),
            program,
        )),
    ));
    targets
}

/// Follow whatever `requests` asks for, one target at a time, until it closes.
/// Switching drops the previous reader, which also kills its `log` processes.
pub async fn follow_requests(
    log_program: PathBuf,
    mut requests: watch::Receiver<LogRequest>,
    events: mpsc::Sender<(u64, LogEvent)>,
) {
    loop {
        let LogRequest { generation, target } = requests.borrow_and_update().clone();
        let events = Sink {
            generation,
            events: &events,
        };
        let follow = async {
            sleep(SETTLE).await;
            match target {
                Some(LogTarget::File(path)) => file::follow(path, &events).await,
                Some(LogTarget::Unified(predicate)) => {
                    unified::follow(&log_program, &predicate, &events).await;
                }
                None => {}
            }
            // Nothing more to read, but only a new request ends the wait.
            std::future::pending::<()>().await;
        };
        tokio::select! {
            changed = requests.changed() => if changed.is_err() { return },
            () = follow => {}
        }
    }
}

struct Sink<'a> {
    generation: u64,
    events: &'a mpsc::Sender<(u64, LogEvent)>,
}

impl Sink<'_> {
    async fn send(&self, event: LogEvent) {
        // The receiver only closes when the program is exiting.
        let _ = self.events.send((self.generation, event)).await;
    }
}
