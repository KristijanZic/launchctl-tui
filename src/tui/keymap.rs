//! The single source of truth for key bindings.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::launchd::actions::Action;

use super::app::Pane;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Down,
    Up,
    PageDown,
    PageUp,
    Top,
    Bottom,
    FocusList,
    FocusRight,
    FocusNext,
    FocusPrevious,
    TogglePlist,
    NextLog,
    ToggleFollow,
    OpenLog,
    Menu,
    Act(Action),
    Edit,
    Search,
    ToggleHidden,
    Back,
    Refresh,
    Quit,
}

/// When the footer mentions a binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Footer {
    Always,
    In(Pane),
    Never,
}

impl Footer {
    pub fn shows_in(self, pane: Pane) -> bool {
        match self {
            Self::Always => true,
            Self::In(only) => only == pane,
            Self::Never => false,
        }
    }
}

pub struct Binding {
    pub command: Command,
    keys: &'static [(KeyModifiers, KeyCode)],
    /// How the keys are written for the user.
    pub keys_text: &'static str,
    pub help: &'static str,
    pub footer: Footer,
}

const NONE: KeyModifiers = KeyModifiers::NONE;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;

const fn binding(
    command: Command,
    keys: &'static [(KeyModifiers, KeyCode)],
    keys_text: &'static str,
    help: &'static str,
    footer: Footer,
) -> Binding {
    Binding {
        command,
        keys,
        keys_text,
        help,
        footer,
    }
}

pub const BINDINGS: &[Binding] = &[
    binding(
        Command::Down,
        &[(NONE, KeyCode::Char('j')), (NONE, KeyCode::Down)],
        "j/k",
        "move",
        Footer::Always,
    ),
    binding(
        Command::Up,
        &[(NONE, KeyCode::Char('k')), (NONE, KeyCode::Up)],
        "k",
        "up",
        Footer::Never,
    ),
    binding(
        Command::FocusNext,
        &[(NONE, KeyCode::Tab)],
        "Tab",
        "pane",
        Footer::Never,
    ),
    binding(
        Command::FocusPrevious,
        &[(NONE, KeyCode::BackTab)],
        "S-Tab",
        "previous pane",
        Footer::Never,
    ),
    binding(
        Command::Menu,
        &[(NONE, KeyCode::Enter)],
        "Enter",
        "actions",
        Footer::Always,
    ),
    binding(
        Command::Act(Action::Start),
        &[(NONE, KeyCode::Char('s'))],
        "s",
        "start",
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Stop),
        &[(NONE, KeyCode::Char('x'))],
        "x",
        "stop",
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Kill),
        &[(NONE, KeyCode::Char('X'))],
        "X",
        "kill",
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Restart),
        &[(NONE, KeyCode::Char('r'))],
        "r",
        "restart",
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Load),
        &[(NONE, KeyCode::Char('b'))],
        "b",
        "load",
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Unload),
        &[(NONE, KeyCode::Char('B'))],
        "B",
        "unload",
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Enable),
        &[(NONE, KeyCode::Char('E'))],
        "E",
        "enable",
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Disable),
        &[(NONE, KeyCode::Char('D'))],
        "D",
        "disable",
        Footer::Never,
    ),
    binding(
        Command::Edit,
        &[(NONE, KeyCode::Char('e'))],
        "e",
        "edit the plist",
        Footer::Never,
    ),
    binding(
        Command::Search,
        &[(NONE, KeyCode::Char('/'))],
        "/",
        "search",
        Footer::In(Pane::List),
    ),
    binding(
        Command::ToggleHidden,
        &[(NONE, KeyCode::Char('a'))],
        "a",
        "Apple",
        Footer::In(Pane::List),
    ),
    binding(
        Command::TogglePlist,
        &[(NONE, KeyCode::Char('p'))],
        "p",
        "plist",
        Footer::Always,
    ),
    binding(
        Command::NextLog,
        &[(NONE, KeyCode::Char('t'))],
        "t",
        "next log",
        Footer::Always,
    ),
    binding(
        Command::ToggleFollow,
        &[(NONE, KeyCode::Char('F'))],
        "F",
        "follow",
        Footer::In(Pane::Logs),
    ),
    binding(
        Command::OpenLog,
        &[(NONE, KeyCode::Char('o'))],
        "o",
        "pager",
        Footer::Always,
    ),
    binding(
        Command::Quit,
        &[(NONE, KeyCode::Char('q')), (CTRL, KeyCode::Char('c'))],
        "q",
        "quit",
        Footer::Always,
    ),
    binding(
        Command::Refresh,
        &[(CTRL, KeyCode::Char('r'))],
        "^R",
        "refresh",
        Footer::Never,
    ),
    binding(
        Command::FocusList,
        &[(NONE, KeyCode::Char('h')), (NONE, KeyCode::Left)],
        "h",
        "go to the list",
        Footer::Never,
    ),
    binding(
        Command::FocusRight,
        &[(NONE, KeyCode::Char('l')), (NONE, KeyCode::Right)],
        "l",
        "go right, then down to the logs",
        Footer::Never,
    ),
    binding(
        Command::Top,
        &[(NONE, KeyCode::Char('g')), (NONE, KeyCode::Home)],
        "g",
        "go to the top",
        Footer::Never,
    ),
    binding(
        Command::Bottom,
        &[(NONE, KeyCode::Char('G')), (NONE, KeyCode::End)],
        "G",
        "go to the bottom",
        Footer::Never,
    ),
    binding(
        Command::PageDown,
        &[(NONE, KeyCode::PageDown), (CTRL, KeyCode::Char('d'))],
        "PgDn",
        "page down",
        Footer::Never,
    ),
    binding(
        Command::PageUp,
        &[(NONE, KeyCode::PageUp), (CTRL, KeyCode::Char('u'))],
        "PgUp",
        "page up",
        Footer::Never,
    ),
    binding(
        Command::Back,
        &[(NONE, KeyCode::Esc)],
        "Esc",
        "clear search, then filters",
        Footer::Never,
    ),
];

/// How to write the key for a command, if it has one.
pub fn keys_for(command: Command) -> Option<&'static str> {
    BINDINGS
        .iter()
        .find(|binding| binding.command == command)
        .map(|binding| binding.keys_text)
}

pub fn lookup(key: KeyEvent) -> Option<Command> {
    // Shift is already part of the character, and terminals differ on
    // whether they also report it.
    let modifiers = key.modifiers - KeyModifiers::SHIFT;
    BINDINGS
        .iter()
        .find(|binding| binding.keys.contains(&(modifiers, key.code)))
        .map(|binding| binding.command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_key_is_bound_twice() {
        let mut keys: Vec<_> = BINDINGS.iter().flat_map(|b| b.keys).collect();
        let total = keys.len();
        keys.sort_by_key(|key| format!("{key:?}"));
        keys.dedup();
        assert_eq!(keys.len(), total);
    }

    #[test]
    fn shift_does_not_matter() {
        let key = |modifiers| KeyEvent::new(KeyCode::Char('G'), modifiers);
        assert_eq!(lookup(key(KeyModifiers::SHIFT)), Some(Command::Bottom));
        assert_eq!(lookup(key(NONE)), Some(Command::Bottom));
    }
}
