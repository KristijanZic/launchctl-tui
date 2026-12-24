//! What can cover the panes: the action menu, dialogs and toasts.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};

use crate::{
    cli::Filter,
    launchd::{
        actions::{Action, Job, Plan, Step, check_edit},
        backend::JobError,
        draft::Draft,
        model::{Service, ServiceId, Source},
    },
};

use super::{
    input,
    keymap::{self, BINDINGS, Command, MOUSE},
};

#[derive(Debug)]
pub enum Modal {
    Menu(Menu),
    Dialog(Dialog),
    Filters(Filters),
    Help(Help),
}

impl Modal {
    /// Keys to show in the footer.
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Self::Menu(_) => vec![("Move", "j/k"), ("Run", "Enter"), ("Close", "Esc")],
            Self::Dialog(_) => vec![("First choice", "Enter")],
            Self::Filters(_) => vec![("Move", "j/k"), ("Toggle", "Space"), ("Close", "Esc")],
            Self::Help(help) if help.typing => {
                vec![("Keep results", "Enter"), ("Erase", "^U"), ("Clear", "Esc")]
            }
            Self::Help(help) => {
                let esc = if help.filter.is_some() {
                    "Clear"
                } else {
                    "Close"
                };
                let search = keymap::keys_for(Command::Search);
                vec![
                    ("Move", "j/k"),
                    ("Run", "Enter"),
                    ("Filter", search),
                    (esc, "Esc"),
                ]
            }
        }
    }

    /// The wheel turned. Unlike the keys, it stops at both ends.
    pub fn wheel(&mut self, by: isize) {
        // Long enough to read around in, so leave the highlight alone.
        if let Self::Help(help) = self {
            help.wheeled = true;
            help.scroll = help.scroll.saturating_add_signed(by);
        } else if let Some((cursor, last)) = self.cursor() {
            *cursor = cursor.saturating_add_signed(by).min(last);
        }
    }

    /// Move the cursor by one, and from either end to the other.
    pub fn step(&mut self, down: bool) {
        if let Self::Help(help) = self {
            help.wheeled = false;
        }
        if let Some((cursor, last)) = self.cursor() {
            *cursor = input::step(*cursor, down, last);
        }
    }

    /// The cursor, and the last place it can be.
    fn cursor(&mut self) -> Option<(&mut usize, usize)> {
        let (cursor, count) = match self {
            Self::Menu(menu) => (&mut menu.cursor, Menu::COMMANDS.len()),
            Self::Filters(filters) => (&mut filters.cursor, Filters::COUNT),
            Self::Help(help) => (&mut help.cursor, help.found.len()),
            Self::Dialog(_) => return None,
        };
        Some((cursor, count.saturating_sub(1)))
    }
}

/// Everything that can be done to one service.
#[derive(Debug)]
pub struct Menu {
    pub id: ServiceId,
    pub cursor: usize,
}

impl Menu {
    pub const COMMANDS: [Command; Action::ALL.len() + 1] = {
        let mut commands = [Command::Edit; Action::ALL.len() + 1];
        let mut index = 0;
        while index < Action::ALL.len() {
            commands[index] = Command::Act(Action::ALL[index]);
            index += 1;
        }
        commands
    };

    /// The name of an entry, and why it isn't possible right now, if so.
    pub fn entry(command: Command, service: &Service) -> (&'static str, Option<String>) {
        match command {
            Command::Act(action) => (action.name(), action.plan(service).err()),
            _ => ("Edit plist", check_edit(service).err()),
        }
    }
}

/// Checkboxes for states, then for sources.
#[derive(Debug, Default)]
pub struct Filters {
    pub cursor: usize,
}

impl Filters {
    const COUNT: usize = Filter::ALL.len() + Source::ALL.len();
}

/// Every keybinding, then what the mouse does, narrowed down by a filter.
#[derive(Debug)]
pub struct Help {
    /// Text to find in the descriptions, or after an `@` in the keys.
    pub filter: Option<String>,
    /// Whether keys go to the filter.
    pub typing: bool,
    /// Indices into [`Help::entries`] of what the filter lets through.
    pub found: Vec<usize>,
    /// Index into `found`.
    pub cursor: usize,
    /// Lines above the first one in view.
    pub scroll: usize,
    /// The wheel was used last, so the highlight may be out of view.
    pub wheeled: bool,
}

/// A line of the keybindings.
pub struct Entry {
    pub section: &'static str,
    pub keys: &'static str,
    pub help: &'static str,
    /// What Enter does, except for the mouse's lines.
    pub command: Option<Command>,
}

impl Default for Help {
    fn default() -> Self {
        Self {
            filter: None,
            typing: false,
            found: (0..Self::entries().count()).collect(),
            cursor: 0,
            scroll: 0,
            wheeled: false,
        }
    }
}

impl Help {
    pub fn entries() -> impl Iterator<Item = Entry> {
        let bindings = BINDINGS.iter().map(|binding| Entry {
            section: binding.group.title(),
            keys: binding.keys_text,
            help: binding.help,
            command: Some(binding.command),
        });
        let mouse = MOUSE.iter().map(|&(keys, help)| Entry {
            section: "Mouse",
            keys,
            help,
            command: None,
        });
        bindings.chain(mouse)
    }

    /// The highlighted command, unless it is something the mouse does.
    pub fn chosen(&self) -> Option<Command> {
        Self::entries().nth(*self.found.get(self.cursor)?)?.command
    }

    /// Start typing, or go on with an earlier filter.
    pub fn start_filter(&mut self) {
        self.filter.get_or_insert_default();
        self.typing = true;
    }

    /// Show everything again, with the same line highlighted.
    pub fn clear_filter(&mut self) {
        let highlighted = self.found.get(self.cursor).copied();
        *self = Self {
            cursor: highlighted.unwrap_or(0),
            ..Self::default()
        };
    }

    /// Handle a key other than Esc while typing.
    pub fn type_key(&mut self, key: KeyEvent) {
        let filter = self.filter.get_or_insert_default();
        if key.code == KeyCode::Enter {
            self.typing = false;
            // Nothing typed is nothing to keep.
            if filter.is_empty() {
                self.clear_filter();
            }
            return;
        }
        if !input::edit(filter, key) {
            return;
        }
        let filter = filter.to_lowercase();
        let words: Vec<&str> = filter.split_whitespace().collect();
        let matches = |entry: &Entry| match filter.trim_start().strip_prefix('@') {
            Some(keys) => !entry.keys.is_empty() && entry.keys.to_lowercase().contains(keys.trim()),
            None => {
                let help = entry.help.to_lowercase();
                words.iter().all(|word| help.contains(word))
            }
        };
        let found = Self::entries().enumerate();
        self.found = found
            .filter(|(_, entry)| matches(entry))
            .map(|(index, _)| index)
            .collect();
        // Many keys contain a letter such as `p`, so prefer the key itself.
        let typed = self.filter.as_deref().unwrap_or("").trim();
        let exact = typed.strip_prefix('@').and_then(|keys| {
            let mut found = self.found.iter();
            found.position(|&index| Self::entries().nth(index).is_some_and(|e| e.keys == keys))
        });
        self.cursor = exact.unwrap_or(0);
        self.scroll = 0;
        self.wheeled = false;
    }
}

#[derive(Debug, Clone)]
pub enum Outcome {
    Close,
    Perform(Job),
    EditAgain(Arc<Draft>),
}

#[derive(Debug)]
pub struct Choice {
    pub key: char,
    pub label: &'static str,
    outcome: Outcome,
}

fn choice(key: char, label: &'static str, outcome: Outcome) -> Choice {
    Choice {
        key,
        label,
        outcome,
    }
}

/// A question. Enter takes the first choice.
#[derive(Debug)]
pub struct Dialog {
    pub title: String,
    pub text: Vec<String>,
    /// Commands that will run, shown exactly.
    pub commands: Vec<String>,
    pub choices: Vec<Choice>,
    /// Whether Esc closes it. Not when that would lose the user's edits.
    escapable: bool,
}

impl Dialog {
    pub fn confirm(plan: Plan) -> Self {
        Self {
            title: format!("{}?", plan.job.title),
            text: plan.notes,
            commands: plan.job.steps.iter().map(Step::to_string).collect(),
            choices: vec![
                choice('y', "Yes", Outcome::Perform(plan.job)),
                choice('n', "No", Outcome::Close),
            ],
            escapable: true,
        }
    }

    pub fn invalid(draft: Arc<Draft>, error: &str) -> Self {
        Self {
            title: "The plist isn't valid".into(),
            text: vec![error.to_owned(), "Nothing has been saved.".into()],
            commands: Vec::new(),
            choices: vec![
                choice('e', "Edit again", Outcome::EditAgain(draft)),
                choice('d', "Discard changes", Outcome::Close),
            ],
            escapable: false,
        }
    }

    /// Offer to save a valid edit, and to reload the job if that's possible.
    pub fn save(draft: Arc<Draft>, reload: Option<Vec<Step>>) -> Self {
        let mut text = vec![draft.path().display().to_string()];
        if draft.is_generated() {
            text.push(
                "This file looks generated by Nix, so the next rebuild will undo your changes."
                    .into(),
            );
        }
        if draft.needs_root() {
            text.push("Saving it needs administrator rights.".into());
        }
        let label = &draft.id.label;
        let save = Step::Save {
            draft: draft.clone(),
            overwrite: false,
        };
        let job = |verb: &str, steps| {
            Outcome::Perform(Job {
                title: format!("{verb} {label}"),
                steps,
                done: 0,
            })
        };
        let mut choices = Vec::new();
        if let Some(reload) = reload {
            text.push(
                "launchd uses the new version only after a reload, which restarts the job.".into(),
            );
            let steps = [vec![save.clone()], reload].concat();
            choices.push(choice(
                'r',
                "Save and reload",
                job("Save and reload", steps),
            ));
        }
        choices.push(choice('s', "Save only", job("Save", vec![save])));
        choices.push(choice('e', "Edit again", Outcome::EditAgain(draft.clone())));
        choices.push(choice('d', "Discard changes", Outcome::Close));
        Self {
            title: "Save changes?".into(),
            text,
            commands: Vec::new(),
            choices,
            escapable: false,
        }
    }

    /// If a job failed while saving, a way to keep the edit. `None` if the
    /// failure had nothing to do with saving.
    pub fn save_failed(job: &Job, error: &JobError) -> Option<Self> {
        let Some(Step::Save { draft, .. }) = job.steps.get(job.done) else {
            return None;
        };
        let mut retry = job.clone();
        let (title, reason, label) = match error {
            JobError::Conflict => {
                retry.steps[job.done] = Step::Save {
                    draft: draft.clone(),
                    overwrite: true,
                };
                (
                    "The file changed while you were editing",
                    "Overwriting it loses the other change.".to_owned(),
                    "Overwrite",
                )
            }
            JobError::Failed(reason) => ("Couldn't save", reason.clone(), "Try again"),
            JobError::NeedsPassword => return None,
        };
        let edit = choice('e', "Edit again", Outcome::EditAgain(draft.clone()));
        let retry = choice('o', label, Outcome::Perform(retry));
        Some(Self {
            title: title.into(),
            text: vec![reason],
            commands: Vec::new(),
            choices: vec![edit, retry, choice('d', "Discard changes", Outcome::Close)],
            escapable: false,
        })
    }

    /// The outcome a key stands for, or the dialog back if it means nothing.
    pub fn choose(self, key: KeyCode) -> Result<Outcome, Self> {
        let index = match key {
            KeyCode::Enter => Some(0),
            KeyCode::Char(c) => self.choices.iter().position(|choice| choice.key == c),
            KeyCode::Esc if self.escapable => return Ok(Outcome::Close),
            _ => None,
        };
        match index {
            Some(index) => Ok(self.take(index)),
            None => Err(self),
        }
    }

    pub fn take(mut self, index: usize) -> Outcome {
        self.choices.swap_remove(index).outcome
    }
}

/// A short message about something that just happened. A key press clears it.
#[derive(Debug, PartialEq, Eq)]
pub struct Toast {
    pub text: String,
    pub is_error: bool,
    /// Snapshots left before a success message goes away by itself.
    left: u8,
}

impl Toast {
    pub fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
            left: 3,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::success(text)
        }
    }

    pub fn job_failed(job: &Job, error: &JobError) -> Self {
        let reason = match error {
            JobError::Failed(reason) => reason.as_str(),
            JobError::Conflict => "the file changed meanwhile",
            JobError::NeedsPassword => "sudo needs a password",
        };
        let mut text = format!("{} failed: {reason}", job.title);
        let finished = &job.steps[..job.done];
        if finished
            .iter()
            .any(|step| matches!(step, Step::Save { .. }))
        {
            text += "\nYour changes were saved.";
        }
        if finished
            .iter()
            .any(|step| matches!(step, Step::Bootout { .. }))
        {
            text += "\nThe service is unloaded now. Press b to try loading it again.";
        }
        Self::error(text)
    }

    /// Count a snapshot. Returns whether the toast has been up long enough;
    /// errors stay until a key is pressed.
    pub fn expire(&mut self) -> bool {
        self.left = self.left.saturating_sub(1);
        !self.is_error && self.left == 0
    }
}
