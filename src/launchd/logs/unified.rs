use std::{
    collections::{HashSet, VecDeque},
    path::Path,
    process::Stdio,
    time::Duration,
};

use serde::Deserialize;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader, Lines},
    process::{Child, ChildStderr, ChildStdout, Command},
    time::{Instant, timeout, timeout_at},
};

use super::{Level, LogEvent, LogLine, MAX_LINES, Sink, StyledText};

const HISTORY: &str = "5m";
const HISTORY_TIMEOUT: Duration = Duration::from_secs(20);
const STREAM_START: Duration = Duration::from_secs(2);
/// Group live lines for this long, so a burst is one update.
const BATCH: Duration = Duration::from_millis(50);
const BATCH_LINES: usize = 500;

/// Select a service's own messages. The name also finds earlier runs, which is
/// where a crash would be; the PID covers programs with an uninformative name.
pub(super) fn predicate(label: &str, pid: Option<u32>, program: Option<&str>) -> String {
    let name = program
        .and_then(|program| Path::new(program).file_name()?.to_str())
        .filter(|name| !is_shared(name))
        .map(|name| format!("process == {}", quote(name)));
    let pid = pid.map(|pid| format!("processIdentifier == {pid}"));
    let subsystem = format!("subsystem == {}", quote(label));
    let clauses: Vec<String> = name.into_iter().chain(pid).chain([subsystem]).collect();
    clauses.join(" OR ")
}

/// Programs so widely used that their name says nothing about the service.
fn is_shared(name: &str) -> bool {
    matches!(
        name,
        "sh" | "bash"
            | "zsh"
            | "dash"
            | "ksh"
            | "fish"
            | "env"
            | "open"
            | "osascript"
            | "perl"
            | "ruby"
            | "node"
            | "java"
            | "wait4path"
    ) || name.to_lowercase().starts_with("python")
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', r"\\").replace('"', "\\\""))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Raw {
    event_type: String,
    timestamp: String,
    mach_timestamp: u64,
    #[serde(rename = "threadID")]
    thread_id: u64,
    message_type: Option<String>,
    category: Option<String>,
    event_message: Option<String>,
}

/// Identifies an event in both history and the live stream. The wall-clock
/// timestamp can't: the two modes compute it slightly differently.
type Key = (u64, u64);

/// Parse one line of `--style ndjson` output, skipping anything that isn't a
/// log message.
pub fn parse_event(json: &str) -> Option<(Key, Vec<LogLine>)> {
    let raw: Raw = serde_json::from_str(json).ok()?;
    if raw.event_type != "logEvent" {
        return None;
    }
    let level = match raw.message_type.as_deref() {
        Some("Error" | "Fault") => Level::Error,
        Some("Info" | "Debug") => Level::Quiet,
        _ => Level::Normal,
    };
    // "2026-12-24 00:28:38.031244+0100" to "00:28:38.031"
    let time = raw.timestamp.get(11..23).unwrap_or(&raw.timestamp);
    let prefix = match raw.category.as_deref() {
        None | Some("") => String::new(),
        Some(category) => format!("[{category}] "),
    };
    let message = prefix + raw.event_message.as_deref().unwrap_or_default();
    let lines = message
        .lines()
        .enumerate()
        .map(|(index, text)| LogLine {
            time: (index == 0).then(|| time.to_owned()),
            level,
            text: StyledText::parse(text),
        })
        .collect();
    Some(((raw.mach_timestamp, raw.thread_id), lines))
}

pub(super) async fn follow(program: &Path, predicate: &str, events: &Sink<'_>) {
    if let Err(problem) = try_follow(program, predicate, events).await {
        events.send(LogEvent::Problem(problem)).await;
    }
}

/// Returns only when reading can't continue.
async fn try_follow(program: &Path, predicate: &str, events: &Sink<'_>) -> Result<(), String> {
    // Start the stream before reading history, so nothing falls between them.
    let stream_args = ["stream", "--level", "info"];
    let mut stream = Process::start(program, &stream_args, predicate)?;
    // The first line is a banner that says the stream is up.
    let banner = timeout(STREAM_START, stream.lines.next_line()).await;
    if matches!(banner, Ok(Ok(None) | Err(_))) {
        return Err(stream.failure().await);
    }

    let mut live = VecDeque::new();
    let history = {
        let read = timeout(HISTORY_TIMEOUT, read_history(program, predicate));
        tokio::pin!(read);
        loop {
            tokio::select! {
                history = &mut read => break history,
                line = stream.lines.next_line() => match line {
                    Ok(Some(line)) => push(&mut live, parse_event(&line)),
                    _ => return Err(stream.failure().await),
                }
            }
        }
    };
    let (mut entries, remark) = match history {
        Ok(Ok(entries)) => (entries, None),
        Ok(Err(problem)) => (VecDeque::new(), Some(problem)),
        Err(_) => (
            VecDeque::new(),
            Some("history took too long to load".into()),
        ),
    };
    let known: HashSet<Key> = entries.iter().map(|(key, _)| *key).collect();
    entries.extend(live.into_iter().filter(|(key, _)| !known.contains(key)));
    entries
        .make_contiguous()
        .sort_by_key(|((time, _), _)| *time);
    let lines: Vec<LogLine> = remark
        .map(LogLine::marker)
        .into_iter()
        .chain(entries.into_iter().flat_map(|(_, lines)| lines))
        .collect();
    if !lines.is_empty() {
        events.send(LogEvent::Lines(lines)).await;
    }
    events.send(LogEvent::CaughtUp).await;

    loop {
        let Ok(Some(first)) = stream.lines.next_line().await else {
            return Err(stream.failure().await);
        };
        let deadline = Instant::now() + BATCH;
        let mut next = Some(first);
        let mut batch = Vec::new();
        while let Some(line) = next {
            // Events already shown can still arrive if the pipe was behind.
            if let Some((key, lines)) = parse_event(&line)
                && !known.contains(&key)
            {
                batch.extend(lines);
            }
            if batch.len() >= BATCH_LINES {
                break;
            }
            next = match timeout_at(deadline, stream.lines.next_line()).await {
                Ok(Ok(line)) => line,
                _ => None,
            };
        }
        if !batch.is_empty() {
            events.send(LogEvent::Lines(batch)).await;
        }
    }
}

type Entries = VecDeque<(Key, Vec<LogLine>)>;

/// Keep only the newest events, however many there are.
fn push(entries: &mut Entries, entry: Option<(Key, Vec<LogLine>)>) {
    if let Some(entry) = entry {
        if entries.len() == MAX_LINES {
            entries.pop_front();
        }
        entries.push_back(entry);
    }
}

async fn read_history(program: &Path, predicate: &str) -> Result<Entries, String> {
    let args = ["show", "--last", HISTORY, "--info", "--no-backtrace"];
    let mut process = Process::start(program, &args, predicate)?;
    let mut entries = Entries::new();
    while let Some(line) = process.lines.next_line().await.map_err(|e| e.to_string())? {
        push(&mut entries, parse_event(&line));
    }
    match process.child.wait().await {
        Ok(status) if status.success() => Ok(entries),
        _ => Err(process.failure().await),
    }
}

/// A running `log` command, killed when dropped.
struct Process {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    stderr: ChildStderr,
}

impl Process {
    fn start(program: &Path, args: &[&str], predicate: &str) -> Result<Self, String> {
        let mut child = Command::new(program)
            .args(args)
            .args(["--style", "ndjson", "--predicate", predicate])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("{}: {e}", program.display()))?;
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        Ok(Self {
            child,
            lines: BufReader::new(stdout).lines(),
            stderr,
        })
    }

    /// Explain why the command stopped, from what it printed.
    async fn failure(&mut self) -> String {
        let mut text = String::new();
        let mut stderr = (&mut self.stderr).take(4096);
        let _ = timeout(Duration::from_secs(1), stderr.read_to_string(&mut text)).await;
        match text.lines().rfind(|line| !line.trim().is_empty()) {
            Some(message) => message.to_owned(),
            None => "the unified log stopped unexpectedly".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predicates_target_the_service() {
        assert_eq!(
            predicate("com.example.a", Some(7), Some("/bin/sh")),
            r#"processIdentifier == 7 OR subsystem == "com.example.a""#
        );
        assert_eq!(
            predicate("com.example.a", Some(7), Some("/opt/bin/tool")),
            r#"process == "tool" OR processIdentifier == 7 OR subsystem == "com.example.a""#
        );
        for shared in ["/bin/sh", "/usr/bin/python3.12"] {
            assert_eq!(predicate("a", None, Some(shared)), r#"subsystem == "a""#);
        }
    }

    #[test]
    fn labels_cannot_break_out_of_the_predicate() {
        assert_eq!(
            predicate(r#"a" OR 1 == 1 OR "\"#, None, None),
            r#"subsystem == "a\" OR 1 == 1 OR \"\\""#
        );
    }
}
