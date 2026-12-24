//! State of the log pane.

use std::{collections::VecDeque, fmt::Write, ops::Range};

use ratatui::layout::{Position, Rect};
use unicode_width::UnicodeWidthChar;

use crate::launchd::logs::{LogEvent, LogLine, LogRequest, LogTarget, MAX_LINES};

/// A character in the log: `(line, character)`, counting the time prefix.
type Spot = (usize, usize);

/// One row of the pane, as of the last draw.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogRow {
    pub line: usize,
    /// The part of the line's characters on this row.
    pub chars: Range<usize>,
}

struct Selection {
    anchor: Spot,
    cursor: Spot,
    /// Whether to follow again once the button is released.
    resume: bool,
}

/// A line as shown and copied.
pub fn full_text(line: &LogLine) -> impl Iterator<Item = char> {
    let time = line.time.iter().flat_map(|time| time.chars().chain([' ']));
    time.chain(line.text.text.chars())
}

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
    /// Rows of the first line that are above the pane, so that pausing doesn't
    /// move anything.
    pub hidden: usize,
    pub rows: Vec<LogRow>,
    selection: Option<Selection>,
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
            hidden: 0,
            rows: Vec::new(),
            selection: None,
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
                if let Some(selection) = &mut self.selection {
                    // Move with the text, or give up if it's gone.
                    let shift = |(line, at): Spot| Some((line.checked_sub(excess)?, at));
                    match (shift(selection.anchor), shift(selection.cursor)) {
                        (Some(anchor), Some(cursor)) => {
                            (selection.anchor, selection.cursor) = (anchor, cursor);
                        }
                        _ => self.selection = None,
                    }
                }
            }
            LogEvent::CaughtUp => self.caught_up = true,
            LogEvent::Problem(problem) => self.problem = Some(problem),
        }
        true
    }

    pub fn scroll(&mut self, by: isize) {
        if by < 0 {
            self.pause();
            // Revealing the rest of a cut-off first line counts as a step.
            let by = by + isize::from(self.hidden > 0);
            self.hidden = 0;
            self.top = self.top.saturating_add_signed(by);
        } else if !self.follow {
            // Moving down from the end resumes following.
            self.follow = by == isize::MAX || self.shown.end >= self.lines.len();
            self.top = self.top.saturating_add_signed(by);
            self.hidden = 0;
        }
    }

    pub fn toggle_follow(&mut self) {
        if self.follow {
            self.pause();
        } else {
            self.follow = true;
        }
    }

    /// Stop following without moving anything. A draw while following leaves
    /// `top` and `hidden` describing what it showed.
    fn pause(&mut self) {
        self.follow = false;
    }

    /// The mouse button went down over the text.
    pub fn press(&mut self, area: Rect, at: Position) {
        let Some(spot) = self.spot(area, at) else {
            return;
        };
        self.selection = Some(Selection {
            anchor: spot,
            cursor: spot,
            resume: self.follow,
        });
        self.pause();
    }

    /// The mouse moved with the button down. Returns whether that matters.
    pub fn drag(&mut self, area: Rect, at: Position) -> bool {
        let spot = self.spot(area, at);
        match (&mut self.selection, spot) {
            (Some(selection), Some(spot)) if selection.cursor != spot => {
                selection.cursor = spot;
                true
            }
            _ => false,
        }
    }

    /// The button went up. Returns the text that was selected.
    pub fn release(&mut self) -> Option<String> {
        let range = self.selected();
        let selection = self.selection.take()?;
        self.follow |= selection.resume;
        // A click without a drag only moves the focus.
        if selection.anchor == selection.cursor {
            return None;
        }
        let ((first, from), (last, to)) = range?;
        let text: Vec<String> = (first..=last)
            .map(|index| {
                let start = if index == first { from } else { 0 };
                let end = if index == last { to + 1 } else { usize::MAX };
                full_text(&self.lines[index])
                    .take(end)
                    .skip(start)
                    .collect()
            })
            .collect();
        Some(text.join("\n"))
    }

    /// The selected characters, first and last included.
    pub fn selected(&self) -> Option<(Spot, Spot)> {
        let Selection { anchor, cursor, .. } = self.selection.as_ref()?;
        Some((*anchor.min(cursor), *anchor.max(cursor)))
    }

    /// The character at a screen position, or the nearest one.
    fn spot(&self, area: Rect, at: Position) -> Option<Spot> {
        let row = usize::from(at.y.saturating_sub(area.y)).min(self.rows.len().checked_sub(1)?);
        let row = &self.rows[row];
        let mut left = usize::from(at.x.saturating_sub(area.x));
        let line = self.lines.get(row.line)?;
        let chars = full_text(line).skip(row.chars.start).take(row.chars.len());
        let mut index = row.chars.start;
        for c in chars {
            let width = c.width().unwrap_or(0);
            if left < width {
                return Some((row.line, index));
            }
            left -= width;
            index += 1;
        }
        // Past the end of the row's text.
        Some((row.line, index.saturating_sub(1).max(row.chars.start)))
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
