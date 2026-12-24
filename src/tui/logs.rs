//! State of the log pane.

use std::{collections::VecDeque, fmt::Write, ops::Range};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use unicode_width::UnicodeWidthChar;

use crate::launchd::logs::{LogEvent, LogLine, LogRequest, LogTarget, MAX_LINES};

use super::input;

/// A character in the log: `(line, character)`, counting the time prefix.
/// Lines are counted among those that the search lets through.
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

fn contains(line: &LogLine, words: &[Vec<char>]) -> bool {
    let text: Vec<char> = full_text(line).map(fold).collect();
    let mut words = words.iter();
    words.all(|word| text.windows(word.len()).any(|part| part == word))
}

/// Lowercase, but still one character each, so that positions stay the same.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

pub struct LogView {
    /// The selected service's logs, and which of them is showing.
    pub sources: Vec<(&'static str, LogTarget)>,
    pub choice: usize,
    pub lines: VecDeque<LogLine>,
    /// How many older lines were dropped to make room.
    dropped: usize,
    /// Show only lines with all of these words.
    pub query: String,
    /// Whether keys go to the query.
    pub typing: bool,
    /// The lines with those words, counted from the first ever received.
    found: VecDeque<usize>,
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
            dropped: 0,
            query: String::new(),
            typing: false,
            found: VecDeque::new(),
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
                let first = self.dropped + self.lines.len();
                if self.is_searching() {
                    let words = self.words();
                    let new = lines.iter().enumerate();
                    let new = new.filter(|(_, line)| contains(line, &words));
                    self.found.extend(new.map(|(index, _)| first + index));
                }
                self.lines.extend(lines);
                let mut excess = self.lines.len().saturating_sub(MAX_LINES);
                self.lines.drain(..excess);
                self.dropped += excess;
                if self.is_searching() {
                    excess = self.found.partition_point(|&line| line < self.dropped);
                    self.found.drain(..excess);
                }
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

    fn is_searching(&self) -> bool {
        !self.query.trim().is_empty()
    }

    fn words(&self) -> Vec<Vec<char>> {
        let words = self.query.split_whitespace();
        words.map(|word| word.chars().map(fold).collect()).collect()
    }

    /// How many lines the search lets through.
    pub fn count(&self) -> usize {
        if self.is_searching() {
            self.found.len()
        } else {
            self.lines.len()
        }
    }

    /// One of those lines.
    pub fn line(&self, index: usize) -> &LogLine {
        &self.lines[self.number(index) - self.dropped]
    }

    /// Its number, counted from the first line ever received.
    fn number(&self, index: usize) -> usize {
        if self.is_searching() {
            self.found[index]
        } else {
            self.dropped + index
        }
    }

    /// The characters of a line that match the search.
    pub fn matched(&self, line: &LogLine) -> Vec<Range<usize>> {
        if !self.is_searching() {
            return Vec::new();
        }
        let text: Vec<char> = full_text(line).map(fold).collect();
        let words = self.words();
        let places = words.iter().flat_map(|word| {
            let windows = text.windows(word.len()).enumerate();
            let found = windows.filter(move |(_, part)| part == word);
            found.map(move |(at, _)| at..at + word.len())
        });
        places.collect()
    }

    /// Handle a key other than Esc while typing. Returns whether it was used.
    pub fn edit_query(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Enter {
            self.typing = false;
            return true;
        }
        self.change_query(|query| input::edit(query, key))
    }

    /// Returns whether there was a search to end.
    pub fn clear_query(&mut self) -> bool {
        let active = self.typing || !self.query.is_empty();
        self.typing = false;
        self.change_query(|query| {
            query.clear();
            true
        });
        active
    }

    fn change_query(&mut self, change: impl FnOnce(&mut String) -> bool) -> bool {
        // Unless following, stay around the same place in the log.
        let top = (self.top < self.count()).then(|| self.number(self.top));
        if !change(&mut self.query) {
            return false;
        }
        self.found.clear();
        if self.is_searching() {
            let words = self.words();
            let lines = self.lines.iter().enumerate();
            let lines = lines.filter(|(_, line)| contains(line, &words));
            self.found = lines.map(|(index, _)| self.dropped + index).collect();
        }
        let top = top.unwrap_or(self.dropped);
        self.top = if self.is_searching() {
            self.found.partition_point(|&line| line < top)
        } else {
            top.saturating_sub(self.dropped)
        };
        self.hidden = 0;
        // These refer to lines by their old position.
        self.selection = None;
        self.rows.clear();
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
            self.follow = by == isize::MAX || self.shown.end >= self.count();
            self.top = self.top.saturating_add_signed(by);
            self.hidden = 0;
        }
    }

    /// Move by one line, and from either end to the other. The newest line is
    /// followed when coming from the oldest.
    pub fn step(&mut self, down: bool) {
        let count = self.count();
        let at_start = self.top == 0 && self.hidden == 0;
        let at_end = self.follow || self.shown.end >= count || self.top >= count.saturating_sub(1);
        match down {
            // All of it is in view, so there is nowhere to go.
            _ if at_start && at_end => self.follow = true,
            true if at_end => self.scroll(isize::MIN),
            false if at_start => self.scroll(isize::MAX),
            true => self.scroll(1),
            false => self.scroll(-1),
        }
        // Until the next draw, it's unknown whether this is the end.
        self.shown.end = 0;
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
                full_text(self.line(index)).take(end).skip(start).collect()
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
        if row.line >= self.count() {
            return None;
        }
        let line = self.line(row.line);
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
