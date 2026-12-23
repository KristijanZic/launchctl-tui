//! The single source of truth for key bindings.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Down,
    Up,
    PageDown,
    PageUp,
    Top,
    Bottom,
    FocusList,
    FocusDetails,
    FocusNext,
    Search,
    ToggleHidden,
    Back,
    Refresh,
    Quit,
}

pub struct Binding {
    pub command: Command,
    keys: &'static [(KeyModifiers, KeyCode)],
    /// How the keys are written for the user.
    pub keys_text: &'static str,
    pub help: &'static str,
    /// Whether the footer shows it.
    pub footer: bool,
}

const NONE: KeyModifiers = KeyModifiers::NONE;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;

const fn binding(
    command: Command,
    keys: &'static [(KeyModifiers, KeyCode)],
    keys_text: &'static str,
    help: &'static str,
    footer: bool,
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
        "j",
        "down",
        true,
    ),
    binding(
        Command::Up,
        &[(NONE, KeyCode::Char('k')), (NONE, KeyCode::Up)],
        "k",
        "up",
        true,
    ),
    binding(
        Command::FocusNext,
        &[(NONE, KeyCode::Tab), (NONE, KeyCode::BackTab)],
        "Tab",
        "switch pane",
        true,
    ),
    binding(
        Command::Search,
        &[(NONE, KeyCode::Char('/'))],
        "/",
        "search",
        true,
    ),
    binding(
        Command::ToggleHidden,
        &[(NONE, KeyCode::Char('a'))],
        "a",
        "show/hide Apple",
        true,
    ),
    binding(
        Command::Refresh,
        &[(CTRL, KeyCode::Char('r'))],
        "^R",
        "refresh",
        true,
    ),
    binding(
        Command::Quit,
        &[(NONE, KeyCode::Char('q')), (CTRL, KeyCode::Char('c'))],
        "q",
        "quit",
        true,
    ),
    binding(
        Command::FocusList,
        &[(NONE, KeyCode::Char('h')), (NONE, KeyCode::Left)],
        "h",
        "focus the list",
        false,
    ),
    binding(
        Command::FocusDetails,
        &[(NONE, KeyCode::Char('l')), (NONE, KeyCode::Right)],
        "l",
        "focus the details",
        false,
    ),
    binding(
        Command::Top,
        &[(NONE, KeyCode::Char('g')), (NONE, KeyCode::Home)],
        "g",
        "go to the top",
        false,
    ),
    binding(
        Command::Bottom,
        &[(NONE, KeyCode::Char('G')), (NONE, KeyCode::End)],
        "G",
        "go to the bottom",
        false,
    ),
    binding(
        Command::PageDown,
        &[(NONE, KeyCode::PageDown), (CTRL, KeyCode::Char('d'))],
        "PgDn",
        "page down",
        false,
    ),
    binding(
        Command::PageUp,
        &[(NONE, KeyCode::PageUp), (CTRL, KeyCode::Char('u'))],
        "PgUp",
        "page up",
        false,
    ),
    binding(
        Command::Back,
        &[(NONE, KeyCode::Esc)],
        "Esc",
        "clear search, then filters",
        false,
    ),
];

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
