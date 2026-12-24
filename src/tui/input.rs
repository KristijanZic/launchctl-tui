//! What the panes and popups have in common.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Change the text of a search box. Returns whether the key did that.
pub fn edit(text: &mut String, key: KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('u') if ctrl => text.clear(),
        KeyCode::Char(c) if !ctrl => text.push(c),
        KeyCode::Backspace => drop(text.pop()),
        _ => return false,
    }
    true
}

/// The place one step down, or up, from `position`. Either end leads to the
/// other.
pub fn step(position: usize, down: bool, last: usize) -> usize {
    match (position, down) {
        (_, true) if position >= last => 0,
        (_, true) => position + 1,
        (0, false) => last,
        (_, false) => (position - 1).min(last),
    }
}
