use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::Duration,
};

use tokio::time::sleep;

use super::{LogEvent, LogLine, Sink, StyledText};

/// How much of an existing file to show, and the most to read at once.
const WINDOW: u64 = 256 * 1024;
const POLL: Duration = Duration::from_millis(250);

/// Follows a file through growth, truncation and rotation.
#[derive(Debug)]
pub struct Tail {
    path: PathBuf,
    open: Option<Open>,
    /// Bytes after the last newline.
    partial: Vec<u8>,
    problem: Option<String>,
    caught_up: bool,
}

#[derive(Debug)]
struct Open {
    file: File,
    identity: (u64, u64),
    position: u64,
}

impl Tail {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            open: None,
            partial: Vec::new(),
            problem: None,
            caught_up: false,
        }
    }

    /// Read whatever changed since the last call. Blocking.
    pub fn poll(&mut self) -> Vec<LogEvent> {
        let mut lines = Vec::new();
        let mut events = Vec::new();
        match self.read(&mut lines) {
            Ok(()) => self.problem = None,
            Err(e) => {
                let problem = match e.kind() {
                    io::ErrorKind::NotFound => {
                        format!("{} doesn't exist yet", self.path.display())
                    }
                    _ => format!("{}: {e}", self.path.display()),
                };
                if self.problem.as_ref() != Some(&problem) {
                    self.problem = Some(problem.clone());
                    events.push(LogEvent::Problem(problem));
                }
            }
        }
        if !lines.is_empty() {
            events.push(LogEvent::Lines(lines));
        }
        if !self.caught_up && self.problem.is_none() {
            self.caught_up = true;
            events.push(LogEvent::CaughtUp);
        }
        events
    }

    fn read(&mut self, lines: &mut Vec<LogLine>) -> io::Result<()> {
        let metadata = fs::metadata(&self.path);
        if let Some(open) = &mut self.open {
            let current = metadata.as_ref().ok().map(|m| (m.dev(), m.ino()));
            // Finish the old file before moving to the one that replaced it.
            let length = open.file.metadata()?.len();
            if length < open.position {
                open.position = 0;
                self.partial.clear();
                lines.push(LogLine::marker("file was truncated"));
            }
            let read = open.read(length, &mut self.partial, lines)?;
            let overlong = self.partial.len() as u64 > WINDOW;
            if overlong || (read == 0 && !self.partial.is_empty()) {
                // No newline is coming soon, so show what there is.
                lines.push(line(&std::mem::take(&mut self.partial)));
            }
            if current.is_none_or(|current| current == open.identity) {
                return Ok(());
            }
            lines.push(LogLine::marker("file was replaced"));
        }
        // Opening a FIFO or device could block or never end.
        if !metadata?.is_file() {
            return Err(io::Error::other(
                "not a regular file, so there is no log to read",
            ));
        }
        let file = File::open(&self.path)?;
        let metadata = file.metadata()?;
        let mut open = Open {
            file,
            identity: (metadata.dev(), metadata.ino()),
            position: 0,
        };
        self.partial.clear();
        open.read(metadata.len(), &mut self.partial, lines)?;
        self.open = Some(open);
        Ok(())
    }
}

impl Open {
    /// Read up to `length`, returning the number of bytes read. When far
    /// behind, jump to the last window instead of reading everything.
    fn read(
        &mut self,
        length: u64,
        partial: &mut Vec<u8>,
        lines: &mut Vec<LogLine>,
    ) -> io::Result<usize> {
        let behind = length.saturating_sub(self.position);
        if behind == 0 {
            return Ok(0);
        }
        let skipped = behind > WINDOW;
        if skipped {
            // One byte early, to see whether the window starts a line.
            self.position = length - WINDOW - 1;
            partial.clear();
        }
        self.file.seek(SeekFrom::Start(self.position))?;
        let mut bytes = Vec::new();
        let read = (&self.file)
            .take(length - self.position)
            .read_to_end(&mut bytes)?;
        self.position += read as u64;
        let mut bytes = bytes.as_slice();
        if skipped {
            lines.push(LogLine::marker("earlier lines not shown"));
            // Drop the line the window starts in the middle of.
            let start = bytes.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
            bytes = &bytes[start..];
        }
        while let Some(end) = bytes.iter().position(|&b| b == b'\n') {
            partial.extend_from_slice(&bytes[..end]);
            lines.push(line(partial));
            partial.clear();
            bytes = &bytes[end + 1..];
        }
        partial.extend_from_slice(bytes);
        Ok(read)
    }
}

fn line(bytes: &[u8]) -> LogLine {
    LogLine {
        text: StyledText::parse(&String::from_utf8_lossy(bytes)),
        ..LogLine::default()
    }
}

pub(super) async fn follow(path: PathBuf, events: &Sink<'_>) {
    let mut tail = Tail::new(path);
    loop {
        let polled = tokio::task::spawn_blocking(move || {
            let events = tail.poll();
            (tail, events)
        });
        let Ok((returned, found)) = polled.await else {
            return events
                .send(LogEvent::Problem("reading the log failed".into()))
                .await;
        };
        tail = returned;
        for event in found {
            events.send(event).await;
        }
        sleep(POLL).await;
    }
}
