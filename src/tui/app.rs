//! UI state. `update` is the only way it changes, and it does no I/O.

use std::{path::PathBuf, sync::Arc};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use nucleo_matcher::{
    Config, Matcher, Utf32Str,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};

use ratatui::layout::{Position, Rect};

use crate::{
    cli::{Cli, Filter},
    launchd::{
        actions::{self, Action, Job},
        backend::JobError,
        draft::{Draft, Review},
        logs::{self, LogEvent, LogRequest, LogTarget},
        model::{Runtime, Service, ServiceId, Snapshot, Source},
        parse::Inspection,
    },
};

use super::layout::{LEAST_HEIGHT, LEAST_WIDTH, Layout, Share};
use super::{
    input,
    keymap::{self, Command},
    logs::LogView,
    modal::{Dialog, Filters, Help, Menu, Modal, Outcome, Toast},
};

#[derive(Debug)]
pub enum Msg {
    Key(KeyEvent),
    Mouse(MouseEvent),
    /// The terminal lost the focus. It doesn't tell when the mouse leaves it.
    FocusLost,
    Resize,
    Snapshot(Snapshot),
    Inspected(ServiceId, Box<Result<Inspection, String>>),
    PlistText(PathBuf, Result<String, String>),
    /// An event for the log request with this generation.
    Log(u64, LogEvent),
    JobDone(Job, Result<(), JobError>),
    Edited(Arc<Draft>, Result<Review, String>),
    /// Something went wrong outside any job.
    Failure(String),
    Quit,
}

/// Work for the runtime to carry out.
#[derive(Debug)]
pub enum Effect {
    /// Take a new snapshot now, without cached lookups.
    Refresh,
    /// Load details for this service, dropping any earlier request.
    Inspect(Option<ServiceId>),
    ReadPlist(Option<PathBuf>),
    FollowLog(LogRequest),
    Perform(Job),
    /// Hand the terminal to `sudo` for a password, then finish the job.
    Authorize(Job),
    /// Hand the terminal to `$EDITOR`.
    Edit(EditRequest),
    /// Hand the terminal to `$PAGER`.
    Page(Paged),
    /// Put text on the clipboard.
    Copy(String),
    /// Keep the sizes of the panes for the next run.
    SaveLayout(Layout),
}

#[derive(Debug)]
pub enum EditRequest {
    Open(ServiceId, PathBuf),
    Again(Arc<Draft>),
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

/// A line between panes that can be dragged. It is made of two borders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Divider {
    /// Between the list and the panes beside it.
    List,
    /// Between the details and the logs below them.
    Details,
}

/// A mouse button held on a divider.
#[derive(Debug)]
struct Grab {
    divider: Divider,
    /// Which of the two borders is held: 0 or 1.
    off: u16,
    /// Without any movement it is just a click.
    moved: bool,
}

/// Where things are on screen, as of the last draw. Used to make sense of
/// mouse events.
#[derive(Debug, Default)]
pub struct Areas {
    /// All the panes, if the list is beside the others.
    pub side_by_side: Option<Rect>,
    /// The details and the logs together, if both are shown.
    pub stacked: Option<Rect>,
    pub list: Rect,
    /// The list's rows, without its border and header.
    pub rows: Rect,
    /// Index of the first row drawn there.
    pub first_row: usize,
    pub details: Rect,
    pub details_tabs: Vec<Rect>,
    /// Values that can be copied by clicking them.
    pub fields: Vec<(Rect, String)>,
    pub logs: Rect,
    pub log_tabs: Vec<Rect>,
    pub log_text: Rect,
    pub modal: Rect,
    /// The explanation under the keybindings.
    pub about: Rect,
    /// Things to pick in the modal, by index.
    pub entries: Vec<(Rect, usize)>,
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
    /// Sources to list.
    pub sources: Vec<Source>,
    /// States to list. Empty means all of them.
    pub filters: Vec<Filter>,
    pub areas: Areas,
    layout: Layout,
    /// The layout in the file.
    saved_layout: Layout,
    /// Where the mouse was last seen.
    pointer: Option<Position>,
    resizing: Option<Grab>,
    /// Bring the selected row into view on the next draw. Off after using the
    /// wheel, which may leave the selection out of sight.
    pub reveal: bool,
    pub details: Option<(ServiceId, Result<Inspection, String>)>,
    /// Show the plist's text instead of the summary.
    pub show_plist: bool,
    pub plist_text: Option<(PathBuf, Result<String, String>)>,
    pub details_scroll: usize,
    pub logs: LogView,
    pub modal: Option<Modal>,
    pub toast: Option<Toast>,
    /// The title of the job that is running.
    pub busy: Option<String>,
    /// Quit once the running job is done.
    pub quitting: bool,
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
            sources: Source::ALL
                .into_iter()
                .filter(|source| cli.all || !source.hidden_by_default())
                .collect(),
            areas: Areas::default(),
            layout: Layout::default(),
            saved_layout: Layout::default(),
            pointer: None,
            resizing: None,
            reveal: true,
            filters: cli.filter.clone(),
            details: None,
            show_plist: false,
            plist_text: None,
            details_scroll: 0,
            logs: LogView::default(),
            modal: None,
            toast: None,
            busy: None,
            quitting: false,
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

    /// Use the layout of an earlier run.
    pub fn restore(&mut self, layout: Layout) {
        self.layout = layout;
        self.saved_layout = layout;
    }

    pub fn update(&mut self, msg: Msg) -> Vec<Effect> {
        let before = self.selected_id();
        let mut effects = self.apply(msg);
        // Leaving a pane ends typing there, but keeps what was found.
        self.searching &= self.focus == Pane::List;
        self.logs.typing &= self.focus == Pane::Logs;
        if self.selected_id() != before {
            self.details_scroll = 0;
            self.logs.choice = 0;
            effects.push(self.inspect());
            effects.extend(self.show_plist.then(|| self.read_plist()));
        }
        // The log to follow depends on the selection, the plist and launchd's
        // answer, so check it after every change instead of at each cause.
        effects.extend(self.follow_log());
        // Not every terminal reports the end of a drag as one would expect, so
        // this goes by what changed.
        if self.layout != self.saved_layout && (self.resizing.is_none() || self.quit) {
            self.saved_layout = self.layout;
            effects.push(Effect::SaveLayout(self.layout));
        }
        effects
    }

    fn apply(&mut self, msg: Msg) -> Vec<Effect> {
        match msg {
            Msg::Key(key) => {
                self.dirty = true;
                self.toast = None;
                if self.modal.is_some() {
                    self.modal_key(key)
                } else {
                    self.key(key)
                }
            }
            Msg::Mouse(event) => {
                let before = self.at_divider();
                self.pointer = Some(Position::new(event.column, event.row));
                let effect = self.mouse(event);
                self.dirty |= self.at_divider() != before;
                effect.into_iter().collect()
            }
            Msg::FocusLost => {
                self.dirty |= self.at_divider().is_some();
                self.pointer = None;
                Vec::new()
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
            Msg::JobDone(job, result) => {
                self.dirty = true;
                self.job_done(job, result)
            }
            Msg::Edited(draft, result) => {
                self.dirty = true;
                self.edited(draft, result);
                Vec::new()
            }
            Msg::Failure(message) => {
                self.toast = Some(Toast::error(message));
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
            // Rows may move, but don't undo the user's scrolling.
            let reveal = self.reveal || self.cursor_in_view();
            self.services = snapshot.services;
            self.warnings = snapshot.warnings;
            self.loaded = true;
            self.rebuild(selected);
            self.reveal = reveal;
            // A menu for a service that is gone must not act on another one.
            if let Some(Modal::Menu(menu)) = &self.modal
                && self.selected_id().as_ref() != Some(&menu.id)
            {
                self.modal = None;
            }
            self.dirty = true;
        }
        if let Some(toast) = &mut self.toast
            && toast.expire()
        {
            self.toast = None;
            self.dirty = true;
        }
        // Run counts can change even when the list doesn't.
        let mut effects = vec![self.inspect()];
        effects.extend(self.show_plist.then(|| self.read_plist()));
        effects
    }

    fn key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let used = if self.searching {
            self.edit_query(key)
        } else {
            self.logs.typing && self.logs.edit_query(key)
        };
        if used {
            return Vec::new();
        }
        let command = keymap::lookup(key);
        let effect = command.and_then(|command| self.command(command));
        effect.into_iter().collect()
    }

    /// Handle a key typed into the search box. Returns whether it was used.
    fn edit_query(&mut self, key: KeyEvent) -> bool {
        if key.code == KeyCode::Enter {
            self.searching = false;
            return true;
        }
        if !input::edit(&mut self.query, key) {
            return false;
        }
        // Jump to the best match for the new query.
        self.rebuild(None);
        true
    }

    fn command(&mut self, command: Command) -> Option<Effect> {
        match command {
            Command::Down => self.step(true),
            Command::Up => self.step(false),
            Command::PageDown => self.scroll(self.page()),
            Command::PageUp => self.scroll(-self.page()),
            Command::Top => self.scroll(isize::MIN),
            Command::Bottom => self.scroll(isize::MAX),
            Command::Focus(pane) => self.focus = pane,
            Command::PreviousTab => return self.switch_tab(false),
            Command::NextTab => return self.switch_tab(true),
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
                if self.focus == Pane::Logs {
                    self.logs.typing = true;
                } else {
                    self.searching = true;
                    self.focus = Pane::List;
                }
            }
            Command::ToggleHidden => {
                let hidden = Source::ALL.into_iter().filter(|s| s.hidden_by_default());
                if hidden.clone().all(|source| self.sources.contains(&source)) {
                    self.sources.retain(|source| !source.hidden_by_default());
                } else {
                    self.sources.retain(|source| !source.hidden_by_default());
                    self.sources.extend(hidden);
                }
                self.rebuild(self.selected_id());
            }
            Command::Back => self.back(),
            Command::Refresh => return Some(Effect::Refresh),
            Command::Quit => self.ask_to_quit(),
            Command::Menu => {
                let id = self.selected_id()?;
                self.modal = Some(Modal::Menu(Menu { id, cursor: 0 }));
            }
            Command::Filters => self.modal = Some(Modal::Filters(Filters::default())),
            Command::Help => self.modal = Some(Modal::Help(Help::default())),
            Command::CopyPlistPath => return self.copy_plist_path(),
            Command::CopyLogPath => return self.copy_log_path(),
            Command::Act(action) => return self.act(action),
            Command::Edit => return self.edit(),
        }
        None
    }

    /// Switch the focused pane's tab, wrapping around. The list has none.
    fn switch_tab(&mut self, forward: bool) -> Option<Effect> {
        match self.focus {
            Pane::List => None,
            // With two tabs, both directions lead to the other one.
            Pane::Details => self.command(Command::TogglePlist),
            Pane::Logs => {
                let count = self.logs.sources.len().max(1);
                let step = if forward { 1 } else { count - 1 };
                self.logs.choice = (self.logs.choice + step) % count;
                None
            }
        }
    }

    /// Undo one level of narrowing: the search first, then the filters.
    fn back(&mut self) {
        if self.focus == Pane::Logs && self.logs.clear_query() {
            return;
        }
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

    /// Whether the selected row was on screen at the last draw.
    pub fn cursor_in_view(&self) -> bool {
        (self.offset..self.offset + self.list_height).contains(&self.cursor)
    }

    fn scroll(&mut self, by: isize) {
        self.reveal |= self.focus == Pane::List;
        self.scroll_pane(self.focus, by);
    }

    fn scroll_pane(&mut self, pane: Pane, by: isize) {
        match self.position(pane) {
            Some((position, last)) => *position = position.saturating_add_signed(by).min(last),
            None => self.logs.scroll(by),
        }
    }

    /// Move by one, and from either end to the other.
    fn step(&mut self, down: bool) {
        self.reveal |= self.focus == Pane::List;
        match self.position(self.focus) {
            Some((position, last)) => *position = input::step(*position, down, last),
            None => self.logs.step(down),
        }
    }

    /// Where a pane is, and the last place it can be. The logs keep their own.
    fn position(&mut self, pane: Pane) -> Option<(&mut usize, usize)> {
        match pane {
            Pane::List => Some((&mut self.cursor, self.rows.len().saturating_sub(1))),
            Pane::Details => Some((
                &mut self.details_scroll,
                self.details_lines.saturating_sub(self.details_height),
            )),
            Pane::Logs => None,
        }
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

    /// Quitting between two steps of a job could leave a service unloaded, so
    /// wait for it, unless the user insists.
    fn ask_to_quit(&mut self) {
        match &self.busy {
            Some(title) if !self.quitting => {
                self.toast = Some(Toast::error(format!(
                    "Quitting when this is done: {title}. Press q again to quit now."
                )));
                self.quitting = true;
            }
            _ => self.quit = true,
        }
    }

    fn act(&mut self, action: Action) -> Option<Effect> {
        let plan = action.plan(self.selected()?);
        match plan {
            Err(reason) => {
                let name = action.name().to_lowercase();
                self.toast = Some(Toast::error(format!("Can't {name}: {reason}.")));
                None
            }
            Ok(plan) if plan.confirm => {
                self.modal = Some(Modal::Dialog(Dialog::confirm(plan)));
                None
            }
            Ok(plan) => self.perform(plan.job),
        }
    }

    fn perform(&mut self, job: Job) -> Option<Effect> {
        if let Some(title) = &self.busy {
            self.toast = Some(Toast::error(format!("Still working on: {title}")));
            return None;
        }
        self.busy = Some(job.title.clone());
        Some(Effect::Perform(job))
    }

    fn job_done(&mut self, job: Job, result: Result<(), JobError>) -> Vec<Effect> {
        if result == Err(JobError::NeedsPassword) {
            return vec![Effect::Authorize(job)];
        }
        self.busy = None;
        match result {
            Ok(()) => self.toast = Some(Toast::success(format!("{}: done", job.title))),
            Err(error) => match Dialog::save_failed(&job, &error) {
                // The user's edits are at stake, so let them decide.
                Some(dialog) => {
                    self.modal = Some(Modal::Dialog(dialog));
                    self.quitting = false;
                }
                None => self.toast = Some(Toast::job_failed(&job, &error)),
            },
        }
        self.quit |= self.quitting;
        vec![Effect::Refresh]
    }

    fn edit(&mut self) -> Option<Effect> {
        if let Some(title) = &self.busy {
            self.toast = Some(Toast::error(format!("Still working on: {title}")));
            return None;
        }
        let service = self.selected()?;
        if let Err(reason) = actions::check_edit(service) {
            self.toast = Some(Toast::error(format!("Can't edit: {reason}.")));
            return None;
        }
        let path = service.plist.as_ref()?.path.clone();
        Some(Effect::Edit(EditRequest::Open(service.id.clone(), path)))
    }

    fn edited(&mut self, draft: Arc<Draft>, result: Result<Review, String>) {
        let service = self.services.iter().find(|service| service.id == draft.id);
        match result {
            Err(error) => self.toast = Some(Toast::error(error)),
            Ok(Review::Unchanged) => self.toast = Some(Toast::success("No changes to save")),
            Ok(Review::Invalid(error)) => {
                self.modal = Some(Modal::Dialog(Dialog::invalid(draft, &error)));
            }
            Ok(Review::Valid) => {
                let reload = service.and_then(actions::reload_after_edit);
                self.modal = Some(Modal::Dialog(Dialog::save(draft, reload)));
            }
        }
    }

    fn modal_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let command = keymap::lookup(key);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && command == Some(Command::Quit) {
            self.ask_to_quit();
            return Vec::new();
        }
        let Some(mut modal) = self.modal.take() else {
            return Vec::new();
        };
        let down = match (key.code, command) {
            (KeyCode::Down, _) => Some(true),
            (KeyCode::Up, _) => Some(false),
            // Letters are text in a filter.
            (_, _) if matches!(&modal, Modal::Help(help) if help.typing) => None,
            (_, Some(Command::Down)) => Some(true),
            (_, Some(Command::Up)) => Some(false),
            _ => None,
        };
        if let Some(down) = down {
            modal.step(down);
            self.modal = Some(modal);
            return Vec::new();
        }
        let effect = match modal {
            Modal::Dialog(dialog) => match dialog.choose(key.code) {
                Ok(outcome) => self.conclude(outcome),
                Err(dialog) => {
                    self.modal = Some(Modal::Dialog(dialog));
                    None
                }
            },
            // Esc undoes the filter first.
            Modal::Help(mut help) if key.code == KeyCode::Esc && help.filter.is_some() => {
                help.clear_filter();
                self.modal = Some(Modal::Help(help));
                None
            }
            _ if key.code == KeyCode::Esc => None,
            Modal::Help(mut help) if help.typing => {
                help.type_key(key);
                self.modal = Some(Modal::Help(help));
                None
            }
            // The key that opened a modal closes it, and so does quit.
            Modal::Menu(_) | Modal::Filters(_) | Modal::Help(_)
                if command == Some(Command::Quit) =>
            {
                None
            }
            Modal::Menu(menu) => {
                let chosen = match (key.code, command) {
                    (KeyCode::Enter, _) => Some(Menu::COMMANDS[menu.cursor]),
                    (_, command) => command.filter(|c| Menu::COMMANDS.contains(c)),
                };
                match chosen {
                    Some(command) => self.menu_command(&menu, command),
                    None => {
                        self.modal = Some(Modal::Menu(menu));
                        None
                    }
                }
            }
            Modal::Filters(filters) => {
                if command != Some(Command::Filters) {
                    if matches!(key.code, KeyCode::Enter | KeyCode::Char(' ')) {
                        self.toggle_filter(filters.cursor);
                    }
                    self.modal = Some(Modal::Filters(filters));
                }
                None
            }
            Modal::Help(mut help) => match (key.code, help.chosen()) {
                (KeyCode::Enter, Some(chosen)) => self.command(chosen),
                _ => {
                    if command == Some(Command::Search) {
                        help.start_filter();
                    }
                    if command != Some(Command::Help) {
                        self.modal = Some(Modal::Help(help));
                    }
                    None
                }
            },
        };
        effect.into_iter().collect()
    }

    fn menu_command(&mut self, menu: &Menu, command: Command) -> Option<Effect> {
        // The list may have changed underneath; act only on what was shown.
        if self.selected_id().as_ref() != Some(&menu.id) {
            return None;
        }
        self.command(command)
    }

    /// Toggle an entry of the filter popup: states first, then sources.
    fn toggle_filter(&mut self, index: usize) {
        fn toggle<T: PartialEq>(items: &mut Vec<T>, item: T) {
            match items.iter().position(|other| *other == item) {
                Some(position) => drop(items.remove(position)),
                None => items.push(item),
            }
        }
        match Filter::ALL.get(index) {
            Some(&filter) => toggle(&mut self.filters, filter),
            None => toggle(&mut self.sources, Source::ALL[index - Filter::ALL.len()]),
        }
        self.rebuild(self.selected_id());
    }

    fn mouse(&mut self, event: MouseEvent) -> Option<Effect> {
        let at = Position::new(event.column, event.row);
        let wheel = match event.kind {
            MouseEventKind::ScrollDown => 3,
            MouseEventKind::ScrollUp => -3,
            MouseEventKind::Down(MouseButton::Left) => {
                self.dirty = true;
                self.toast = None;
                if let Some(modal) = self.modal.take() {
                    return self.click_modal(modal, at);
                }
                self.resizing = self.grab(at).map(|(divider, off)| Grab {
                    divider,
                    off,
                    moved: false,
                });
                if self.resizing.is_some() {
                    return None;
                }
                return self.click(at);
            }
            // No button is down, even if the terminal didn't report its release.
            MouseEventKind::Moved => {
                self.resizing = None;
                return None;
            }
            MouseEventKind::Drag(MouseButton::Left) if self.resizing.is_some() => {
                self.resize(at);
                return None;
            }
            MouseEventKind::Up(MouseButton::Left) if self.resizing.is_some() => {
                // Titles and tabs are on these borders too.
                let clicked = self.resizing.take().is_some_and(|grab| !grab.moved);
                self.dirty |= clicked;
                return if clicked { self.click(at) } else { None };
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                self.dirty |= self.logs.drag(self.areas.log_text, at);
                return None;
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let text = self.logs.release()?;
                self.dirty = true;
                return Some(self.copy(text));
            }
            _ => return None,
        };
        self.dirty = true;
        if let Some(modal) = &mut self.modal {
            modal.wheel(wheel);
        } else {
            match self.pane_at(at) {
                // Unlike the keys, the wheel leaves the selection alone.
                Some(Pane::List) => {
                    let last = self.rows.len().saturating_sub(self.list_height);
                    self.offset = self.offset.saturating_add_signed(wheel).min(last);
                    self.reveal = false;
                }
                Some(pane) => self.scroll_pane(pane, wheel),
                None => {}
            }
        }
        None
    }

    /// The divider that the mouse is dragging, or could start to.
    pub fn at_divider(&self) -> Option<Divider> {
        match &self.resizing {
            Some(grab) => self.both_sides(grab.divider).map(|_| grab.divider),
            None if self.modal.is_some() => None,
            None => self.grab(self.pointer?).map(|(divider, _)| divider),
        }
    }

    /// The panes on both sides of a divider, if it is on screen.
    fn both_sides(&self, divider: Divider) -> Option<Rect> {
        match divider {
            Divider::List => self.areas.side_by_side,
            Divider::Details => self.areas.stacked,
        }
    }

    /// The two borders that make up a divider, if it is on screen.
    pub fn borders(&self, divider: Divider) -> Option<Rect> {
        let all = self.both_sides(divider)?;
        let borders = match divider {
            Divider::List => Rect {
                x: self.areas.list.right().saturating_sub(1),
                width: 2,
                ..all
            },
            Divider::Details => Rect {
                y: self.areas.details.bottom().saturating_sub(1),
                height: 2,
                ..all
            },
        };
        Some(borders.intersection(all))
    }

    /// The divider at this position, and which of its two borders is there.
    fn grab(&self, at: Position) -> Option<(Divider, u16)> {
        [Divider::List, Divider::Details]
            .into_iter()
            .find_map(|divider| {
                let borders = self.borders(divider).filter(|area| area.contains(at))?;
                let off = match divider {
                    Divider::List => at.x - borders.x,
                    Divider::Details => at.y - borders.y,
                };
                Some((divider, off))
            })
    }

    fn resize(&mut self, at: Position) {
        let Some(grab) = &mut self.resizing else {
            return;
        };
        grab.moved = true;
        let (divider, off) = (grab.divider, grab.off);
        let Some(all) = self.both_sides(divider) else {
            return;
        };
        let (to, start, of, least, share) = match divider {
            Divider::List => (
                at.x,
                all.x,
                all.width,
                LEAST_WIDTH,
                &mut self.layout.list_width,
            ),
            Divider::Details => (
                at.y,
                all.y,
                all.height,
                LEAST_HEIGHT,
                &mut self.layout.details_height,
            ),
        };
        let size = (to + 1).saturating_sub(off + start);
        let size = Share { size, of }.out_of(of, least);
        let new = Some(Share { size, of });
        self.dirty |= *share != new;
        *share = new;
    }

    /// How wide to draw the list beside the other panes.
    pub fn list_width(&self, all: u16) -> u16 {
        let half = Share { size: 1, of: 2 };
        self.layout
            .list_width
            .unwrap_or(half)
            .out_of(all, LEAST_WIDTH)
    }

    /// How high to draw the details above the logs, once that was chosen.
    pub fn details_height(&self, all: u16) -> Option<u16> {
        Some(self.layout.details_height?.out_of(all, LEAST_HEIGHT))
    }

    fn pane_at(&self, at: Position) -> Option<Pane> {
        [
            (self.areas.list, Pane::List),
            (self.areas.details, Pane::Details),
            (self.areas.logs, Pane::Logs),
        ]
        .into_iter()
        .find_map(|(area, pane)| area.contains(at).then_some(pane))
    }

    fn click(&mut self, at: Position) -> Option<Effect> {
        self.focus = self.pane_at(at)?;
        let hit = |areas: &[Rect]| areas.iter().position(|area| area.contains(at));
        if self.areas.rows.contains(at) {
            let index = self.areas.first_row + usize::from(at.y - self.areas.rows.y);
            if index < self.rows.len() {
                self.cursor = index;
            }
        } else if let Some(tab) = hit(&self.areas.details_tabs) {
            if self.show_plist != (tab == 1) {
                return self.command(Command::TogglePlist);
            }
        } else if let Some(tab) = hit(&self.areas.log_tabs) {
            self.logs.choice = tab;
        } else if self.areas.log_text.contains(at) {
            self.logs.press(self.areas.log_text, at);
        } else if let Some((_, value)) =
            self.areas.fields.iter().find(|(area, _)| area.contains(at))
        {
            let value = value.clone();
            return Some(self.copy(value));
        }
        None
    }

    fn click_modal(&mut self, modal: Modal, at: Position) -> Option<Effect> {
        let entry = self
            .areas
            .entries
            .iter()
            .find_map(|(area, index)| area.contains(at).then_some(*index));
        let Some(index) = entry else {
            // Clicking away closes anything but a question.
            let inside = self.areas.modal.contains(at) || self.areas.about.contains(at);
            if matches!(modal, Modal::Dialog(_)) || inside {
                self.modal = Some(modal);
            }
            return None;
        };
        match modal {
            Modal::Menu(menu) => self.menu_command(&menu, Menu::COMMANDS[index]),
            Modal::Dialog(dialog) => self.conclude(dialog.take(index)),
            Modal::Filters(_) => {
                self.toggle_filter(index);
                self.modal = Some(Modal::Filters(Filters { cursor: index }));
                None
            }
            // A click only highlights, to read about it first.
            Modal::Help(mut help) => {
                help.cursor = index;
                self.modal = Some(Modal::Help(help));
                None
            }
        }
    }

    fn copy(&mut self, text: String) -> Effect {
        let shown: String = text.chars().take(60).collect();
        self.toast = Some(Toast::success(match text.lines().count() {
            0 | 1 if shown.len() == text.len() => format!("Copied {shown}"),
            0 | 1 => format!("Copied {shown}…"),
            lines => format!("Copied {lines} lines"),
        }));
        Effect::Copy(text)
    }

    fn copy_plist_path(&mut self) -> Option<Effect> {
        match &self.selected()?.plist {
            Some(plist) => {
                let path = plist.path.display().to_string();
                Some(self.copy(path))
            }
            None => {
                self.toast = Some(Toast::error("This job has no plist"));
                None
            }
        }
    }

    fn copy_log_path(&mut self) -> Option<Effect> {
        match self.logs.target()? {
            LogTarget::File(path) => {
                let path = path.display().to_string();
                Some(self.copy(path))
            }
            LogTarget::Unified(_) => {
                self.toast = Some(Toast::error("The unified log isn't a file"));
                None
            }
        }
    }

    fn conclude(&mut self, outcome: Outcome) -> Option<Effect> {
        match outcome {
            Outcome::Close => None,
            Outcome::Perform(job) => {
                let effect = self.perform(job.clone());
                if effect.is_none()
                    && let Some(dialog) = Dialog::save_failed(
                        &job,
                        &JobError::Failed("another job is still running".into()),
                    )
                {
                    self.modal = Some(Modal::Dialog(dialog));
                }
                effect
            }
            Outcome::EditAgain(draft) => Some(Effect::Edit(EditRequest::Again(draft))),
        }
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
                self.toast = Some(Toast::error("There is no log to open yet"));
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

        self.reveal = true;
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
        self.sources.contains(&service.source)
            && (self.filters.is_empty() || self.filters.iter().any(|f| f.matches(service)))
    }
}
