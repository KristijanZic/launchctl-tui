//! The single source of truth for key bindings: the keyboard, footer, help
//! and command palette all read this table.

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
    Focus(Pane),
    PreviousTab,
    NextTab,
    FocusNext,
    FocusPrevious,
    FocusList,
    FocusRight,
    Menu,
    Edit,
    Search,
    Filters,
    ToggleHidden,
    Back,
    TogglePlist,
    NextLog,
    ToggleFollow,
    OpenLog,
    CopyPlistPath,
    CopyLogPath,
    Refresh,
    Palette,
    Help,
    Quit,
    Act(Action),
}

/// When the footer mentions a binding, and in which words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Footer {
    Always(&'static str),
    In(Pane, &'static str),
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Move,
    Act,
    Find,
    View,
    Other,
}

impl Group {
    pub const ALL: [Self; 5] = [Self::Move, Self::Act, Self::Find, Self::View, Self::Other];

    pub fn title(self) -> &'static str {
        match self {
            Self::Move => "Move",
            Self::Act => "Act",
            Self::Find => "Find",
            Self::View => "View",
            Self::Other => "Other",
        }
    }
}

pub struct Binding {
    pub command: Command,
    /// Empty for commands that only the menu and palette offer.
    keys: &'static [(KeyModifiers, KeyCode)],
    /// How the main key is written for the user.
    pub keys_text: &'static str,
    pub help: &'static str,
    pub group: Group,
    pub footer: Footer,
}

const NONE: KeyModifiers = KeyModifiers::NONE;
const CTRL: KeyModifiers = KeyModifiers::CONTROL;

const fn binding(
    command: Command,
    keys: &'static [(KeyModifiers, KeyCode)],
    keys_text: &'static str,
    help: &'static str,
    group: Group,
    footer: Footer,
) -> Binding {
    Binding {
        command,
        keys,
        keys_text,
        help,
        group,
        footer,
    }
}

pub const BINDINGS: &[Binding] = &[
    binding(
        Command::Down,
        &[(NONE, KeyCode::Char('j')), (NONE, KeyCode::Down)],
        "j",
        "move down",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::Up,
        &[(NONE, KeyCode::Char('k')), (NONE, KeyCode::Up)],
        "k",
        "move up",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::PageDown,
        &[(NONE, KeyCode::PageDown), (CTRL, KeyCode::Char('d'))],
        "PgDn",
        "move down a page",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::PageUp,
        &[(NONE, KeyCode::PageUp), (CTRL, KeyCode::Char('u'))],
        "PgUp",
        "move up a page",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::Top,
        &[(NONE, KeyCode::Char('g')), (NONE, KeyCode::Home)],
        "g",
        "go to the top",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::Bottom,
        &[(NONE, KeyCode::Char('G')), (NONE, KeyCode::End)],
        "G",
        "go to the bottom",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::Focus(Pane::List),
        &[(NONE, KeyCode::Char('1'))],
        "1",
        "go to the services pane",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::Focus(Pane::Details),
        &[(NONE, KeyCode::Char('2'))],
        "2",
        "go to the details pane",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::Focus(Pane::Logs),
        &[(NONE, KeyCode::Char('3'))],
        "3",
        "go to the logs pane",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::PreviousTab,
        &[(NONE, KeyCode::Char('['))],
        "[",
        "previous tab of this pane",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::NextTab,
        &[(NONE, KeyCode::Char(']'))],
        "]",
        "next tab of this pane",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::FocusNext,
        &[(NONE, KeyCode::Tab)],
        "Tab",
        "go to the next pane",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::FocusPrevious,
        &[(NONE, KeyCode::BackTab)],
        "S-Tab",
        "go to the previous pane",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::FocusList,
        &[(NONE, KeyCode::Char('h')), (NONE, KeyCode::Left)],
        "h",
        "go to the list",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::FocusRight,
        &[(NONE, KeyCode::Char('l')), (NONE, KeyCode::Right)],
        "l",
        "go right, then down to the logs",
        Group::Move,
        Footer::Never,
    ),
    binding(
        Command::Menu,
        &[(NONE, KeyCode::Enter)],
        "Enter",
        "choose an action for this service",
        Group::Act,
        Footer::In(Pane::List, "Actions"),
    ),
    binding(
        Command::Act(Action::Start),
        &[(NONE, KeyCode::Char('s'))],
        "s",
        "start the service",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Stop),
        &[(NONE, KeyCode::Char('x'))],
        "x",
        "stop the service (SIGTERM)",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Kill),
        &[(NONE, KeyCode::Char('X'))],
        "X",
        "kill the service (SIGKILL)",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Restart),
        &[(NONE, KeyCode::Char('r'))],
        "r",
        "restart the service",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Load),
        &[(NONE, KeyCode::Char('b'))],
        "b",
        "load the service (bootstrap)",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Unload),
        &[(NONE, KeyCode::Char('B'))],
        "B",
        "unload the service (bootout)",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Reload),
        &[],
        "",
        "reload the service after its plist changed",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Enable),
        &[(NONE, KeyCode::Char('E'))],
        "E",
        "enable the service",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Act(Action::Disable),
        &[(NONE, KeyCode::Char('D'))],
        "D",
        "disable the service",
        Group::Act,
        Footer::Never,
    ),
    binding(
        Command::Edit,
        &[(NONE, KeyCode::Char('e'))],
        "e",
        "edit the plist",
        Group::Act,
        Footer::In(Pane::Details, "Edit"),
    ),
    binding(
        Command::Search,
        &[(NONE, KeyCode::Char('/'))],
        "/",
        "search by label",
        Group::Find,
        Footer::In(Pane::List, "Search"),
    ),
    binding(
        Command::Filters,
        &[(NONE, KeyCode::Char('f'))],
        "f",
        "filter by state and source",
        Group::Find,
        Footer::In(Pane::List, "Filter"),
    ),
    binding(
        Command::ToggleHidden,
        &[(NONE, KeyCode::Char('a'))],
        "a",
        "show or hide Apple and submitted jobs",
        Group::Find,
        Footer::In(Pane::List, "Apple"),
    ),
    binding(
        Command::Back,
        &[(NONE, KeyCode::Esc)],
        "Esc",
        "clear the search, then the filters",
        Group::Find,
        Footer::Never,
    ),
    binding(
        Command::TogglePlist,
        &[(NONE, KeyCode::Char('p'))],
        "p",
        "switch between details and plist",
        Group::View,
        Footer::Never,
    ),
    binding(
        Command::NextLog,
        &[(NONE, KeyCode::Char('t'))],
        "t",
        "switch between stdout, stderr and unified log",
        Group::View,
        Footer::Never,
    ),
    binding(
        Command::ToggleFollow,
        &[(NONE, KeyCode::Char('F'))],
        "F",
        "follow or pause the log",
        Group::View,
        Footer::In(Pane::Logs, "Follow"),
    ),
    binding(
        Command::OpenLog,
        &[(NONE, KeyCode::Char('o'))],
        "o",
        "open the log in $PAGER",
        Group::View,
        Footer::In(Pane::Logs, "Pager"),
    ),
    binding(
        Command::CopyPlistPath,
        &[(NONE, KeyCode::Char('y'))],
        "y",
        "copy the plist path",
        Group::Other,
        Footer::In(Pane::Details, "Copy path"),
    ),
    binding(
        Command::CopyLogPath,
        &[(NONE, KeyCode::Char('Y'))],
        "Y",
        "copy the log path",
        Group::Other,
        Footer::In(Pane::Logs, "Copy path"),
    ),
    binding(
        Command::Refresh,
        &[(CTRL, KeyCode::Char('r'))],
        "^R",
        "refresh now",
        Group::Other,
        Footer::Never,
    ),
    binding(
        Command::Palette,
        &[(CTRL, KeyCode::Char('p'))],
        "^P",
        "find any command",
        Group::Other,
        Footer::Always("Commands"),
    ),
    binding(
        Command::Help,
        &[(NONE, KeyCode::Char('?'))],
        "?",
        "show all keybinds",
        Group::Other,
        Footer::Never,
    ),
    binding(
        Command::Quit,
        &[(NONE, KeyCode::Char('q')), (CTRL, KeyCode::Char('c'))],
        "q",
        "quit",
        Group::Other,
        Footer::Always("Quit"),
    ),
];

/// What the mouse does, for the list of keybinds.
pub const MOUSE: [(&str, &str); 4] = [
    ("click", "select a service, pane, tab or choice"),
    ("click", "copy a value in the details"),
    ("drag", "copy text from the log"),
    ("wheel", "scroll what is under the pointer"),
];

impl Command {
    /// What there is to know beyond the short description, if anything.
    pub fn about(self) -> Option<&'static str> {
        let text = match self {
            Self::Down | Self::Up | Self::PageDown | Self::PageUp | Self::Top | Self::Bottom => {
                return None;
            }
            Self::Focus(_) | Self::FocusNext | Self::FocusPrevious | Self::FocusList => {
                return None;
            }
            Self::CopyPlistPath | Self::Help => return None,
            Self::FocusRight => {
                "Goes from the services to the details, and from there to the logs."
            }
            Self::PreviousTab | Self::NextTab => {
                "In the details, switches between Details and Plist. In the logs, switches between the service's logs. The services pane has no tabs."
            }
            Self::Menu => {
                "Lists everything that can be done to the selected service, with the reason next to whatever isn't possible right now."
            }
            Self::Act(Action::Start) => {
                "Runs a loaded service now, without waiting for its schedule or trigger."
            }
            Self::Act(Action::Stop) => {
                "Asks the service to exit, so it can clean up first. If its plist sets KeepAlive, launchd may start it again; unload it to keep it stopped."
            }
            Self::Act(Action::Kill) => {
                "Ends the service at once, without letting it clean up or save. For when stopping it doesn't work."
            }
            Self::Act(Action::Restart) => {
                "Stops the service if it is running, then starts it. A changed plist isn't read again; reload the service for that."
            }
            Self::Act(Action::Load) => {
                "Makes launchd read the plist and manage the service, starting it if the plist says so. A disabled service is enabled first."
            }
            Self::Act(Action::Unload) => {
                "Stops the service and makes launchd forget it. Unless it is disabled, it loads again at the next login or restart."
            }
            Self::Act(Action::Reload) => {
                "Unloads the service and loads it again, which stops it if it is running. launchd only reads a plist when loading it."
            }
            Self::Act(Action::Enable) => {
                "Allows launchd to load the service again. This doesn't load or start it by itself."
            }
            Self::Act(Action::Disable) => {
                "Keeps launchd from loading the service again, even after a restart. If it is loaded now, it stays loaded until you unload it."
            }
            Self::Edit => {
                "Opens a copy in $VISUAL or $EDITOR. It replaces the plist only if it is valid and you confirm."
            }
            Self::Search => {
                "The letters you type don't have to be next to each other in the label. Enter keeps the results and Esc clears them."
            }
            Self::Filters => {
                "Lists only services in the states you check, such as failed or disabled, and from the sources you check."
            }
            Self::ToggleHidden => {
                "Apple's services are part of macOS and can't be changed. Submitted jobs were handed to launchd by a running app, without a plist."
            }
            Self::Back => {
                "Clears one of them each time. With neither in use, goes to the services pane."
            }
            Self::TogglePlist => "Works from any pane, without going to the details.",
            Self::NextLog => {
                "Works from any pane, without going to the logs. The unified log is the one macOS keeps for all programs, narrowed down to this service."
            }
            Self::ToggleFollow => {
                "Following keeps the newest lines in view. Scrolling up pauses too, so the text holds still while you read."
            }
            Self::OpenLog => {
                "Opens the whole log file. For the unified log, opens the lines loaded so far. Uses less if $PAGER isn't set."
            }
            Self::CopyLogPath => {
                "Copies the path of the log shown in the logs pane. The unified log isn't a file, so it has no path."
            }
            Self::Refresh => "The list also refreshes by itself every 2 seconds.",
            Self::Palette => {
                "Type part of what a command does to find it, then press Enter to run it."
            }
            Self::Quit => {
                "If a change is still being made, waits for it to finish. Press it again to quit at once."
            }
        };
        Some(text)
    }
}

/// Footer hints for a pane: `(name, keys)`, most useful first. The last one
/// leads to all the others.
pub fn hints(pane: Pane) -> Vec<(&'static str, &'static str)> {
    // One hint for a pair of bindings.
    let mut hints = vec![("Move", "j/k")];
    if pane != Pane::List {
        hints.push(("Tabs", "[/]"));
    }
    hints.extend(BINDINGS.iter().filter_map(|binding| match binding.footer {
        Footer::Always(name) => Some((name, binding.keys_text)),
        Footer::In(only, name) if only == pane => Some((name, binding.keys_text)),
        _ => None,
    }));
    hints.push(("Keybinds", keys_for(Command::Help)));
    hints
}

/// How to write the key for a command. Empty if it has none.
pub fn keys_for(command: Command) -> &'static str {
    BINDINGS
        .iter()
        .find(|binding| binding.command == command)
        .map_or("", |binding| binding.keys_text)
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
