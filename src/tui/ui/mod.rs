mod details;
mod list;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType},
};

use crate::launchd::model::State;

use super::{app::App, keymap::BINDINGS};

/// Below this width the panes stack instead of sitting side by side.
const WIDE: u16 = 100;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [main, footer] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());
    let halves = [Constraint::Percentage(50); 2];
    let [left, right] = if main.width >= WIDE {
        Layout::horizontal(halves).areas(main)
    } else {
        Layout::vertical(halves).areas(main)
    };
    list::draw(frame, left, app);
    details::draw(frame, right, app);
    draw_footer(frame, footer, app);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    if let Some(warning) = app.warnings.first() {
        let more = match app.warnings.len() - 1 {
            0 => String::new(),
            n => format!(" (+{n} more)"),
        };
        let text = format!(" Incomplete: {warning}{more}");
        return frame.render_widget(Line::from(text).yellow(), area);
    }
    let mut spans = Vec::new();
    let mut width = 0;
    let hints: Vec<(&str, &str)> = if app.searching {
        vec![("Enter", "keep results"), ("Esc", "clear"), ("^U", "erase")]
    } else {
        BINDINGS
            .iter()
            .filter(|binding| binding.footer)
            .map(|binding| (binding.keys_text, binding.help))
            .collect()
    };
    for (keys, help) in hints {
        // Drop hints that don't fit rather than cutting one in half.
        let hint = [
            Span::from(format!(" {keys}")).cyan().bold(),
            Span::from(format!(" {help} ")),
        ];
        width += hint.iter().map(Span::width).sum::<usize>();
        if width > area.width.into() {
            break;
        }
        spans.extend(hint);
    }
    frame.render_widget(Line::from(spans), area);
}

fn pane(title: String, focused: bool) -> Block<'static> {
    let border = if focused {
        Style::new().fg(Color::Cyan)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(title, Style::reset()))
}

/// A distinct glyph per state, so colour is never the only cue.
fn state_glyph(state: State) -> Span<'static> {
    match state {
        State::Running => "●".green(),
        State::Failed => "✗".red(),
        State::Stopped => "○".into(),
        State::Unloaded => "◌".dark_gray(),
        State::Unknown => "?".yellow(),
    }
}
