//! What can cover the panes: the action menu, dialogs and toasts.

use std::sync::Arc;

use crossterm::event::KeyCode;
use nucleo_matcher::{
    Matcher, Utf32Str,
    pattern::{AtomKind, CaseMatching, Normalization, Pattern},
};

use crate::{
    cli::Filter,
    launchd::{
        actions::{Action, Job, Plan, Step, check_edit},
        backend::JobError,
        draft::Draft,
        model::{Service, ServiceId, Source},
    },
};

use super::keymap::{BINDINGS, Binding, Command, MOUSE};

#[derive(Debug)]
pub enum Modal {
    Menu(Menu),
    Dialog(Dialog),
    Palette(Palette),
    Filters(Filters),
    Help(Help),
}

impl Modal {
    /// Keys to show in the footer.
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self {
            Self::Menu(_) => vec![("Move", "j/k"), ("Run", "Enter"), ("Close", "Esc")],
            Self::Dialog(_) => vec![("First choice", "Enter")],
            Self::Palette(_) => vec![("Move", "↑/↓"), ("Run", "Enter"), ("Close", "Esc")],
            Self::Filters(_) => vec![("Move", "j/k"), ("Toggle", "Space"), ("Close", "Esc")],
            Self::Help(_) => vec![("Move", "j/k"), ("Run", "Enter"), ("Close", "Esc")],
        }
    }

    /// The wheel turned.
    pub fn wheel(&mut self, by: isize) {
        match self {
            // Long enough to read around in, so leave the highlight alone.
            Self::Help(help) => {
                help.wheeled = true;
                help.scroll = help.scroll.saturating_add_signed(by);
            }
            _ => self.step(by),
        }
    }

    /// Move the cursor.
    pub fn step(&mut self, by: isize) {
        let (cursor, count) = match self {
            Self::Menu(menu) => (&mut menu.cursor, Menu::COMMANDS.len()),
            Self::Palette(palette) => (&mut palette.cursor, palette.found.len()),
            Self::Filters(filters) => (&mut filters.cursor, Filters::COUNT),
            Self::Help(help) => {
                help.wheeled = false;
                (&mut help.cursor, Help::COUNT)
            }
            Self::Dialog(_) => return,
        };
        *cursor = cursor
            .saturating_add_signed(by)
            .min(count.saturating_sub(1));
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

/// Every command, found by typing part of its description.
#[derive(Debug)]
pub struct Palette {
    pub query: String,
    pub cursor: usize,
    /// Indices into `BINDINGS`, best match first.
    found: Vec<usize>,
}

impl Palette {
    pub fn new(matcher: &mut Matcher) -> Self {
        let mut palette = Self {
            query: String::new(),
            cursor: 0,
            found: Vec::new(),
        };
        palette.search(matcher);
        palette
    }

    pub fn entries(&self) -> impl Iterator<Item = &'static Binding> {
        self.found.iter().map(|&index| &BINDINGS[index])
    }

    pub fn command(&self, index: usize) -> Option<Command> {
        self.found.get(index).map(|&index| BINDINGS[index].command)
    }

    pub fn chosen(&self) -> Option<Command> {
        self.command(self.cursor)
    }

    pub fn edit(&mut self, key: KeyCode, ctrl: bool, matcher: &mut Matcher) {
        match key {
            KeyCode::Char('u') if ctrl => self.query.clear(),
            KeyCode::Char(c) if !ctrl => self.query.push(c),
            KeyCode::Backspace => drop(self.query.pop()),
            _ => return,
        }
        self.search(matcher);
    }

    fn search(&mut self, matcher: &mut Matcher) {
        let pattern = Pattern::new(
            &self.query,
            CaseMatching::Ignore,
            Normalization::Smart,
            AtomKind::Fuzzy,
        );
        let mut buffer = Vec::new();
        let mut scored: Vec<(u32, usize)> = BINDINGS
            .iter()
            .enumerate()
            .filter_map(|(index, binding)| {
                let help = Utf32Str::new(binding.help, &mut buffer);
                Some((pattern.score(help, matcher)?, index))
            })
            .collect();
        scored.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        self.found = scored.into_iter().map(|(_, index)| index).collect();
        self.cursor = 0;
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

/// Every keybind, then what the mouse does.
#[derive(Debug, Default)]
pub struct Help {
    /// Index into `BINDINGS`, and past its end into `MOUSE`.
    pub cursor: usize,
    /// Lines above the first one in view.
    pub scroll: usize,
    /// The wheel was used last, so the highlight may be out of view.
    pub wheeled: bool,
}

impl Help {
    const COUNT: usize = BINDINGS.len() + MOUSE.len();

    /// The highlighted command, unless it is something the mouse does.
    pub fn chosen(&self) -> Option<Command> {
        BINDINGS.get(self.cursor).map(|binding| binding.command)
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
