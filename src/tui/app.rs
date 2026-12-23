//! UI state. `update` is the only way it changes, and it does no I/O.

use std::path::PathBuf;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};

use crate::{
    cli::{Cli, Filter},
    launchd::{
        logs::{self, LogEvent, LogRequest, LogTarget},
        model::{Runtime, Service, ServiceId, Snapshot},
        parse::Inspection,
    },
};

use super::{
    keymap::{self, Command},
    logs::LogView,
};

#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    Resize,
    Snapshot(Snapshot),
    Inspected(ServiceId, Box<Result<Inspection, String>>),
    PlistText(PathBuf, Result<String, String>),
    /// An event for the log request with this generation.
    Log(u64, LogEvent),
    /// Something to tell the user until the next key press.
    Notice(String),
    Quit,
}

/// Work for the runtime to carry out.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Take a new snapshot now, without cached lookups.
    Refresh,
    /// Load details for this service, dropping any earlier request.
    Inspect(Option<ServiceId>),
    ReadPlist(Option<PathBuf>),
    FollowLog(LogRequest),
    /// Hand the terminal to `$PAGER`.
    Page(Paged),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Paged {
    File(PathBuf),
    Text(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    List,
    Details,
    Logs,
}

impl Pane {
    fn next(self) -> Self {
        match self {
            Self::List => Self::Details,
            Self::Details => Self::Logs,
            Self::Logs => Self::List,
        }
    }
}

/// A visible row: an index into `services`, plus the characters that matched.
#[derive(Debug)]
pub struct Row {
    pub service: usize,
    pub matched: Vec<u32>,
}

pub struct App {
    pub services: Vec<Service>,
    pub warnings: Vec<String>,
    pub loaded: bool,
    pub rows: Vec<Row>,
    /// Index into `rows`.
    pub cursor: usize,
    /// First row on screen.
    pub offset: usize,
    pub focus: Pane,
    pub query: String,
    pub searching: bool,
    pub show_hidden: bool,
    pub filters: Vec<Filter>,
    pub details: Option<(ServiceId, Result<Inspection, String>)>,
    /// Show the plist's text instead of the summary.
    pub show_plist: bool,
    pub plist_text: Option<(PathBuf, Result<String, String>)>,
    pub details_scroll: usize,
    pub logs: LogView,
    pub notice: Option<String>,
    /// Heights and extent from the last draw, used for paging and clamping.
    pub list_height: usize,
    pub details_height: usize,
    pub details_lines: usize,
    pub dirty: bool,
    pub quit: bool,
    matcher: Matcher,
}

impl App {
    pub fn new(cli: &Cli) -> Self {
        Self {
            services: Vec::new(),
            warnings: Vec::new(),
            loaded: false,
            rows: Vec::new(),
            cursor: 0,
            offset: 0,
            focus: Pane::List,
            query: String::new(),
            searching: false,
            show_hidden: cli.all,
            filters: cli.filter.clone(),
            details: None,
            show_plist: false,
            plist_text: None,
            details_scroll: 0,
            logs: LogView::default(),
            notice: None,
            list_height: 1,
            details_height: 1,
            details_lines: 0,
            dirty: true,
            quit: false,
            matcher: Matcher::new(Config::DEFAULT),
        }
    }

    pub fn selected(&self) -> Option<&Service> {
        self.rows
            .get(self.cursor)
            .map(|row| &self.services[row.service])
    }

    /// The loaded details, if they belong to the selected service.
    pub fn selected_details(&self) -> Option<&Result<Inspection, String>> {
        let (id, details) = self.details.as_ref()?;
        (self.selected()?.id == *id).then_some(details)
    }

    /// The text of the selected service's plist, once it has been read.
    pub fn selected_plist_text(&self) -> Option<&Result<String, String>> {
        let (path, text) = self.plist_text.as_ref()?;
        (self.selected()?.plist.as_ref()?.path == *path).then_some(text)
    }

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        let mut effects = self.apply(msg);
        // The log to follow depends on the selection, the plist and launchd's
        // answer, so check it after every change instead of at each cause.
        effects.extend(self.follow_log());
        effects
    }

    fn apply(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Key(key) => {
                self.dirty = true;
                self.notice = None;
                self.key(key)
            }
            Msg::Resize => {
                self.dirty = true;
                Vec::new()
            }
            Msg::Snapshot(snapshot) => self.snapshot(snapshot),
            Msg::Inspected(id, result) => {
                let current = self.selected().is_some_and(|service| service.id == id);
                let details = Some((id, *result));
                if current && self.details != details {
                    self.details = details;
                    self.dirty = true;
                }
                Vec::new()
            }
            Msg::PlistText(path, text) => {
                let text = Some((path, text));
                if self.plist_text != text {
                    self.plist_text = text;
                    self.dirty = true;
                }
                Vec::new()
            }
            Msg::Log(generation, event) => {
                self.dirty |= self.logs.receive(generation, event);
                Vec::new()
            }
            Msg::Notice(notice) => {
                self.notice = Some(notice);
                self.dirty = true;
                Vec::new()
            }
            Msg::Quit => {
                self.quit = true;
                Vec::new()
            }
        }
    }

    fn snapshot(&mut self, snapshot: Snapshot) -> Vec<Effect> {
        let changed = !self.loaded
            || self.services != snapshot.services
            || self.warnings != snapshot.warnings;
        if changed {
            let selected = self.selected_id();
            self.services = snapshot.services;
            self.warnings = snapshot.warnings;
            self.loaded = true;
            self.rebuild(selected);
            self.dirty = true;
        }
        // Run counts can change even when the list doesn't.
        let mut effects = vec![self.inspect()];
        effects.extend(self.show_plist.then(|| self.read_plist()));
        effects
    }

    fn key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let before = self.selected_id();
        let mut effects = Vec::new();
        if !(self.searching && self.edit_query(key))
            && let Some(command) = keymap::lookup(key)
        {
            effects.extend(self.command(command));
        }
        if self.selected_id() != before {
            self.details_scroll = 0;
            self.logs.choice = 0;
            effects.push(self.inspect());
            effects.extend(self.show_plist.then(|| self.read_plist()));
        }
        effects
    }

    /// Handle a key typed into the search box. Returns whether it was used.
    fn edit_query(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => self.query.clear(),
            KeyCode::Char(c) if !ctrl => self.query.push(c),
            KeyCode::Backspace => {
                self.query.pop();
            }
            KeyCode::Enter => {
                self.searching = false;
                return true;
            }
            _ => return false,
        }
        // Jump to the best match for the new query.
        self.rebuild(None);
        true
    }

    fn command(&mut self, command: Command) -> Option<Effect> {
        match command {
            Command::Down => self.scroll(1),
            Command::Up => self.scroll(-1),
            Command::PageDown => self.scroll(self.page()),
            Command::PageUp => self.scroll(-self.page()),
            Command::Top => self.scroll(isize::MIN),
            Command::Bottom => self.scroll(isize::MAX),
            Command::FocusList => self.focus = Pane::List,
            Command::FocusRight => {
                self.focus = match self.focus {
                    Pane::List => Pane::Details,
                    Pane::Details | Pane::Logs => Pane::Logs,
                }
            }
            Command::FocusNext => self.focus = self.focus.next(),
            // With three panes, two steps forward is one step back.
            Command::FocusPrevious => self.focus = self.focus.next().next(),
            Command::TogglePlist => {
                self.show_plist = !self.show_plist;
                self.details_scroll = 0;
                return self.show_plist.then(|| self.read_plist());
            }
            Command::NextLog => self.logs.choice += 1,
            Command::ToggleFollow => self.logs.toggle_follow(),
            Command::OpenLog => return self.open_log(),
            Command::Search => {
                self.searching = true;
                self.focus = Pane::List;
            }
            Command::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                self.rebuild(self.selected_id());
            }
            Command::Back => self.back(),
            Command::Refresh => return Some(Effect::Refresh),
            Command::Quit => self.quit = true,
        }
        None
    }

    /// Undo one level of narrowing: the search first, then the filters.
    fn back(&mut self) {
        self.searching = false;
        if !self.query.is_empty() {
            self.query.clear();
        } else if !self.filters.is_empty() {
            self.filters.clear();
        } else {
            self.focus = Pane::List;
            return;
        }
        self.rebuild(self.selected_id());
    }

    fn page(&self) -> isize {
        let height = match self.focus {
            Pane::List => self.list_height,
            Pane::Details => self.details_height,
            Pane::Logs => self.logs.height,
        };
        height.saturating_sub(1).max(1) as isize
    }

    fn scroll(&mut self, by: isize) {
        let (position, last) = match self.focus {
            Pane::List => (&mut self.cursor, self.rows.len().saturating_sub(1)),
            Pane::Details => (
                &mut self.details_scroll,
                self.details_lines.saturating_sub(self.details_height),
            ),
            Pane::Logs => return self.logs.scroll(by),
        };
        *position = position.saturating_add_signed(by).min(last);
    }

    fn selected_id(&self) -> Option<ServiceId> {
        self.selected().map(|service| service.id.clone())
    }

    fn inspect(&self) -> Effect {
        // launchd knows nothing about a job that isn't loaded.
        let loaded = self
            .selected()
            .filter(|service| matches!(service.runtime, Runtime::Loaded { .. }));
        Effect::Inspect(loaded.map(|service| service.id.clone()))
    }

    fn read_plist(&self) -> Effect {
        let plist = self.selected().and_then(|service| service.plist.as_ref());
        Effect::ReadPlist(plist.map(|plist| plist.path.clone()))
    }

    /// Switch the log pane if it is following the wrong thing.
    fn follow_log(&mut self) -> Option<Effect> {
        let sources = self.selected().map_or_else(Vec::new, |service| {
            let live = self.selected_details().and_then(|live| live.as_ref().ok());
            logs::targets(service, live)
        });
        self.logs.set_sources(sources).map(Effect::FollowLog)
    }

    fn open_log(&mut self) -> Option<Effect> {
        let paged = match self.logs.target()? {
            LogTarget::File(path) if path.is_file() => Paged::File(path.clone()),
            LogTarget::Unified(_) if !self.logs.lines.is_empty() => Paged::Text(self.logs.text()),
            _ => {
                self.notice = Some("There is no log to open yet".into());
                return None;
            }
        };
        Some(Effect::Page(paged))
    }

    /// Recompute the visible rows. Keeps `selected` under the cursor if it is
    /// still visible; `None` moves to the first row.
    fn rebuild(&mut self, selected: Option<ServiceId>) {
        let pattern = Pattern::new(
            &self.query,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        let mut buffer = Vec::new();
        let mut scored = Vec::new();
        for (index, service) in self.services.iter().enumerate() {
            if !self.shown(service) {
                continue;
            }
            let mut matched = Vec::new();
            let label = Utf32Str::new(&service.id.label, &mut buffer);
            if let Some(score) = pattern.indices(label, &mut self.matcher, &mut matched) {
                matched.sort_unstable();
                matched.dedup();
                scored.push((
                    score,
                    Row {
                        service: index,
                        matched,
                    },
                ));
            }
        }
        // Stable, so equal scores stay alphabetical.
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        self.rows = scored.into_iter().map(|(_, row)| row).collect();

        let last = self.rows.len().saturating_sub(1);
        self.cursor = match selected {
            None => 0,
            Some(id) => self
                .rows
                .iter()
                .position(|row| self.services[row.service].id == id)
                .unwrap_or(self.cursor.min(last)),
        };
    }

    fn shown(&self, service: &Service) -> bool {
        (self.show_hidden || !service.source.hidden_by_default())
            && (self.filters.is_empty() || self.filters.iter().any(|f| f.matches(service)))
    }
}
