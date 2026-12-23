//! State of the log pane.

use std::{collections::VecDeque, fmt::Write, ops::Range};

use crate::launchd::logs::{LogEvent, LogLine, LogRequest, LogTarget, MAX_LINES};

pub struct LogView {
    /// The selected service's logs, and which of them is showing.
    pub sources: Vec<(&'static str, LogTarget)>,
    pub choice: usize,
    pub lines: VecDeque<LogLine>,
    /// Why there may be nothing to show.
    pub problem: Option<String>,
    /// Whether existing content has been read, so "empty" can be trusted.
    pub caught_up: bool,
    /// Stick to the newest line.
    pub follow: bool,
    /// First line shown while not following.
    pub top: usize,
    /// Lines on screen and the pane's height, from the last draw.
    pub shown: Range<usize>,
    pub height: usize,
    generation: u64,
    current: Option<LogTarget>,
}

impl Default for LogView {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            choice: 0,
            lines: VecDeque::new(),
            problem: None,
            caught_up: false,
            follow: true,
            top: 0,
            shown: 0..0,
            height: 1,
            generation: 0,
            current: None,
        }
    }
}

impl LogView {
    pub fn target(&self) -> Option<&LogTarget> {
        self.current.as_ref()
    }

    /// Update what can be shown. Returns a request if that changes the log
    /// being followed, in which case the old lines are gone.
    pub fn set_sources(&mut self, sources: Vec<(&'static str, LogTarget)>) -> Option<LogRequest> {
        self.sources = sources;
        self.choice %= self.sources.len().max(1);
        let target = self
            .sources
            .get(self.choice)
            .map(|(_, target)| target.clone());
        if target == self.current {
            return None;
        }
        *self = Self {
            sources: std::mem::take(&mut self.sources),
            choice: self.choice,
            height: self.height,
            generation: self.generation + 1,
            current: target.clone(),
            ..Self::default()
        };
        Some(LogRequest {
            generation: self.generation,
            target,
        })
    }

    /// Returns whether the event changed anything.
    pub fn receive(&mut self, generation: u64, event: LogEvent) -> bool {
        if generation != self.generation {
            return false;
        }
        match event {
            LogEvent::Lines(lines) => {
                self.problem = None;
                self.lines.extend(lines);
                let excess = self.lines.len().saturating_sub(MAX_LINES);
                self.lines.drain(..excess);
                self.top = self.top.saturating_sub(excess);
            }
            LogEvent::CaughtUp => self.caught_up = true,
            LogEvent::Problem(problem) => self.problem = Some(problem),
        }
        true
    }

    pub fn scroll(&mut self, by: isize) {
        if by < 0 {
            if self.follow {
                self.top = self.shown.start;
                self.follow = false;
            }
            self.top = self.top.saturating_add_signed(by);
        } else if !self.follow {
            // Moving down from the end resumes following.
            self.follow = by == isize::MAX || self.shown.end >= self.lines.len();
            self.top = self.top.saturating_add_signed(by);
        }
    }

    pub fn toggle_follow(&mut self) {
        self.follow = !self.follow;
        self.top = self.shown.start;
    }

    pub fn text(&self) -> String {
        let mut text = String::new();
        for line in &self.lines {
            let time = line.time.as_deref().unwrap_or_default();
            // Writing to a String can't fail.
            let _ = writeln!(text, "{time:<12} {}", line.text.text);
        }
        text
    }
}
