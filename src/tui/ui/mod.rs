mod details;
mod list;
mod logs;
mod modal;
mod plist;
mod wrap;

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
    let [services, details, logs] = if main.width >= WIDE {
        let [left, right] = Layout::horizontal([Constraint::Fill(1); 2]).areas(main);
        let [top, bottom] = Layout::vertical([Constraint::Fill(1); 2]).areas(right);
        [left, top, bottom]
    } else {
        Layout::vertical([Constraint::Fill(1); 3]).areas(main)
    };
    list::draw(frame, services, app);
    details::draw(frame, details, app);
    logs::draw(frame, logs, app);
    draw_footer(frame, footer, app);
    modal::draw(frame, main, app);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    if let Some(title) = &app.busy {
        return frame.render_widget(Line::from(format!(" Working: {title}…")).cyan(), area);
    }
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
    let hints: Vec<(&str, &str)> = if let Some(modal) = &app.modal {
        modal.hints()
    } else if app.searching {
        vec![("Enter", "keep results"), ("Esc", "clear"), ("^U", "erase")]
    } else {
        BINDINGS
            .iter()
            .filter(|binding| binding.footer.shows_in(app.focus))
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

/// Tab-like names, with the current one standing out.
fn tabs<'a>(names: impl IntoIterator<Item = &'a str>, current: usize) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    for (index, name) in names.into_iter().enumerate() {
        if index > 0 {
            spans.push("│".dark_gray());
        }
        let name = Span::from(format!(" {name} "));
        spans.push(if index == current {
            name.bold()
        } else {
            name.dark_gray()
        });
    }
    spans
}

fn pane<'a>(title: impl Into<Line<'a>>, focused: bool) -> Block<'a> {
    let border = if focused {
        Style::new().fg(Color::Cyan)
    } else {
        Style::new().fg(Color::DarkGray)
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(title.into().style(Style::reset()))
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
