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

use unicode_width::UnicodeWidthStr;

use crate::launchd::model::State;

use super::{
    app::{App, Areas, Pane},
    keymap,
};

/// Below this width the panes stack instead of sitting side by side.
const WIDE: u16 = 100;
/// Below this height stacked panes would be useless, so only one is shown.
const TALL: u16 = 18;

pub fn draw(frame: &mut Frame, app: &mut App) {
    app.areas = Areas::default();
    let [main, footer] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());
    let [services, details, logs] = if main.width >= WIDE {
        let [left, right] = Layout::horizontal([Constraint::Fill(1); 2]).areas(main);
        let [top, bottom] = Layout::vertical([Constraint::Fill(1); 2]).areas(right);
        [left, top, bottom]
    } else {
        Layout::vertical([Constraint::Fill(1); 3]).areas(main)
    };
    if main.width < WIDE && main.height < TALL {
        match app.focus {
            Pane::List => list::draw(frame, main, app),
            Pane::Details => details::draw(frame, main, app),
            Pane::Logs => logs::draw(frame, main, app),
        }
    } else {
        list::draw(frame, services, app);
        details::draw(frame, details, app);
        logs::draw(frame, logs, app);
    }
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
    let mut hints = if let Some(modal) = &app.modal {
        modal.hints()
    } else if app.searching {
        vec![("Keep results", "Enter"), ("Erase", "^U"), ("Clear", "Esc")]
    } else {
        keymap::hints(app.focus)
    };
    // Drop whole hints until the rest fit, but keep the last, the way out.
    let width = |hints: &[(&str, &str)]| -> usize {
        let hint = |(name, keys): &(&str, &str)| name.width() + 2 + keys.width();
        1 + hints.iter().map(hint).sum::<usize>() + hints.len().saturating_sub(1) * 3
    };
    while hints.len() > 1 && width(&hints) > area.width.into() {
        hints.remove(hints.len() - 2);
    }
    let mut spans = vec![Span::from(" ")];
    for (index, (name, keys)) in hints.into_iter().enumerate() {
        if index > 0 {
            spans.push(" | ".dark_gray());
        }
        spans.push(format!("{name}: ").into());
        spans.push(keys.fg(ACTIVE).bold());
    }
    frame.render_widget(Line::from(spans), area);
}

/// Marks the focused pane, and the open tab of every pane.
const ACTIVE: Color = Color::Cyan;
const BETWEEN_TABS: &str = " - ";
/// Cells of a pane's title before its own text: `─[1]─`.
const NUMBER_WIDTH: u16 = 5;

/// The name of an open tab.
fn active(name: &str) -> Span<'_> {
    name.fg(ACTIVE).bold()
}

/// The names of a pane's tabs, with the open one standing out.
fn tabs<'a>(names: impl IntoIterator<Item = &'a str>, current: usize) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    for (index, name) in names.into_iter().enumerate() {
        if index > 0 {
            spans.push(BETWEEN_TABS.dark_gray());
        }
        spans.push(if index == current {
            active(name)
        } else {
            name.dark_gray()
        });
    }
    spans
}

/// Where [`tabs`] puts each name, when `before` cells of the pane's own title
/// precede them.
fn tab_areas<'a>(pane: Rect, before: u16, names: impl IntoIterator<Item = &'a str>) -> Vec<Rect> {
    let mut x = pane.x + 1 + NUMBER_WIDTH + before;
    names
        .into_iter()
        .map(|name| {
            let width = name.len() as u16;
            let area = Rect::new(x, pane.y, width, 1).intersection(pane);
            x += width + BETWEEN_TABS.len() as u16;
            area
        })
        .collect()
}

fn border(focused: bool) -> Style {
    Style::new().fg(if focused { ACTIVE } else { Color::DarkGray })
}

/// A numbered pane, with the border running between the parts of its title:
/// `╭─[1]─Services 13/16─failed───╮`.
fn pane(number: u8, parts: Vec<Vec<Span<'_>>>, focused: bool) -> Block<'_> {
    let border = border(focused);
    let mut title = vec![Span::styled(format!("─[{number}]"), border)];
    for part in parts {
        title.push(Span::styled("─", border));
        title.extend(part);
    }
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Line::from(title).style(Style::reset()))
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
