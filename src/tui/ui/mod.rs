mod details;
mod list;
mod logs;
mod modal;
mod plist;
mod wrap;

use std::ops::Range;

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
    app::{App, Areas, Divider, Pane},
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
        app.areas.side_by_side = Some(main);
        let left = Constraint::Length(app.list_width(main.width));
        let [left, right] = Layout::horizontal([left, Constraint::Fill(1)]).areas(main);
        let [top, bottom] = Layout::vertical([Constraint::Fill(1); 2]).areas(right);
        [left, top, bottom]
    } else {
        Layout::vertical([Constraint::Fill(1); 3]).areas(main)
    };
    let together = details.union(logs);
    let [details, logs] = match app.details_height(together.height) {
        Some(height) => {
            Layout::vertical([Constraint::Length(height), Constraint::Fill(1)]).areas(together)
        }
        None => [details, logs],
    };
    if main.width < WIDE && main.height < TALL {
        match app.focus {
            Pane::List => list::draw(frame, main, app),
            Pane::Details => details::draw(frame, main, app),
            Pane::Logs => logs::draw(frame, main, app),
        }
    } else {
        app.areas.stacked = Some(together);
        list::draw(frame, services, app);
        details::draw(frame, details, app);
        logs::draw(frame, logs, app);
    }
    draw_scrollbars(frame, app);
    if let Some(divider) = app.at_divider() {
        highlight(frame, app, divider);
    }
    draw_footer(frame, footer, app);
    modal::draw(frame, main, app);
}

/// Thicken the two borders of a divider.
fn highlight(frame: &mut Frame, app: &App, divider: Divider) {
    let Some(borders) = app.borders(divider) else {
        return;
    };
    let buffer = frame.buffer_mut();
    for at in borders.positions() {
        let cell = &mut buffer[at];
        // The corners and joints meet the thin lines of the other borders.
        let thick = match (divider, cell.symbol()) {
            (Divider::List, "│") => "┃",
            (Divider::List, "╮") => "┒",
            (Divider::List, "╯") => "┚",
            (Divider::List, "┤") => "┨",
            (Divider::List, "╭") => "┎",
            (Divider::List, "╰") => "┖",
            (Divider::List, "├") => "┠",
            // The scrollbar is thick already.
            (Divider::List, "▐") => "▐",
            (Divider::Details, "─") => "━",
            (Divider::Details, "╮") => "┑",
            (Divider::Details, "╯") => "┙",
            (Divider::Details, "╭") => "┍",
            (Divider::Details, "╰") => "┕",
            // Titles stay as they are.
            _ => continue,
        };
        cell.set_symbol(thick);
        cell.set_style(Style::new().fg(ACTIVE).bold());
    }
}

/// Mark what part of each pane is in view on its right border, unless all is.
fn draw_scrollbars(frame: &mut Frame, app: &App) {
    let logs = &app.logs;
    let list = app.offset..app.offset + app.list_height;
    let details = app.details_scroll..app.details_scroll + app.details_height;
    // Counted in log lines, since wrapping all of them would be slow. Part of
    // the first one may be hidden.
    let log = logs.top..logs.shown.end.max(logs.top + 1);
    let cut_off = logs.hidden > 0;
    for (pane, area, view, total, cut_off) in [
        (Pane::List, app.areas.list, list, app.rows.len(), false),
        (
            Pane::Details,
            app.areas.details,
            details,
            app.details_lines,
            false,
        ),
        (Pane::Logs, app.areas.logs, log, logs.count(), cut_off),
    ] {
        // Panes that aren't on screen have no area.
        let inside = area.height.saturating_sub(2);
        let search = search_of(app, pane).map_or(0, |_| search_height(inside));
        let track = Rect::new(
            area.right().saturating_sub(1),
            area.y + 1,
            1,
            inside - search,
        );
        if cut_off || view.start > 0 || view.end < total {
            draw_thumb(frame, track, view, total, border(app, pane));
        }
    }
}

/// What a pane is searched for, and whether that is still being typed.
fn search_of(app: &App, pane: Pane) -> Option<(&str, bool)> {
    let (text, typing) = match pane {
        Pane::List => (app.query.as_str(), app.searching),
        Pane::Details => return None,
        Pane::Logs => (app.logs.query.as_str(), app.logs.typing),
    };
    (typing || !text.is_empty()).then_some((text, typing))
}

/// Rows of a pane that its search box takes: a separator, if that leaves
/// enough for the content, and the text.
fn search_height(inside: u16) -> u16 {
    match inside {
        0..4 => inside.min(1),
        _ => 2,
    }
}

/// Draw a pane's search box, if it has one, and return what is left.
fn draw_search(frame: &mut Frame, area: Rect, inner: Rect, app: &App, pane: Pane) -> Rect {
    let Some((text, typing)) = search_of(app, pane) else {
        return inner;
    };
    let height = search_height(inner.height);
    if height == 0 {
        return inner;
    }
    let style = border(app, pane);
    if height > 1 {
        draw_separator(frame, area, inner.bottom() - 2, style);
    }
    let line = prompt("Search: ", text, typing, inner.width.into());
    let place = Rect::new(inner.x, inner.bottom() - 1, inner.width, 1);
    frame.render_widget(line, place);
    Rect {
        height: inner.height - height,
        ..inner
    }
}

/// A line across a box, joined to its border.
fn draw_separator(frame: &mut Frame, area: Rect, y: u16, style: Style) {
    let line = "─".repeat(usize::from(area.width).saturating_sub(2));
    let place = Rect::new(area.x, y, area.width, 1).intersection(area);
    frame.render_widget(Line::styled(format!("├{line}┤"), style), place);
}

/// The text of a search box. Its end stays in view, where the typing happens.
/// Only the label is coloured.
fn prompt(label: &'static str, text: &str, typing: bool, width: usize) -> Line<'static> {
    let room = width.saturating_sub(label.len() + 1);
    let skip = text.chars().count().saturating_sub(room);
    let text: String = text.chars().skip(skip).collect();
    let caret = if typing { "▏" } else { "" };
    Line::from(vec![label.fg(SEARCHING), format!("{text}{caret}").into()])
}

/// Draw a scrollbar's thumb over the piece of border next to what scrolls.
fn draw_thumb(frame: &mut Frame, track: Rect, view: Range<usize>, total: usize, style: Style) {
    // A shorter track couldn't show a position.
    if total == 0 || track.height < 2 {
        return;
    }
    for row in thumb(track.height.into(), view, total) {
        let place = Rect::new(track.x, track.y + row as u16, 1, 1);
        frame.render_widget(Span::styled("▐", style), place);
    }
}

/// The rows of a scrollbar's thumb. It touches an end of the track only when
/// the view does, as far as there is room to tell.
fn thumb(track: usize, view: Range<usize>, total: usize) -> Range<usize> {
    let size = (track * view.len() / total).clamp(1, track - 1);
    let room = track - size;
    let start = if view.end >= total {
        room
    } else if view.start == 0 {
        0
    } else {
        // At least one step from both ends.
        (room * view.start / (total - view.len())).clamp(1, room.max(2) - 1)
    };
    start..start + size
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
    } else if app.searching || app.logs.typing {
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
            spans.push(" | ".into());
        }
        spans.push(format!("{name}: {keys}").into());
    }
    frame.render_widget(Line::from(spans).fg(HINTS), area);
}

// The colours are those of lazygit's default theme.
/// Marks the focused pane, and the open tab of every pane.
const ACTIVE: Color = Color::Green;
/// Takes the place of `ACTIVE` where something is searched for.
const SEARCHING: Color = Color::Cyan;
const HINTS: Color = Color::Blue;

/// Whether keys go to a pane. Popups take them all.
fn is_focused(app: &App, pane: Pane) -> bool {
    app.focus == pane && app.modal.is_none()
}

/// The colour of a pane's open tab, and of its border while focused.
fn accent(app: &App, pane: Pane) -> Color {
    if is_focused(app, pane) && search_of(app, pane).is_some() {
        SEARCHING
    } else {
        ACTIVE
    }
}

fn border(app: &App, pane: Pane) -> Style {
    if is_focused(app, pane) {
        Style::new().fg(accent(app, pane)).bold()
    } else {
        Style::new()
    }
}

const BETWEEN_TABS: &str = " - ";
/// Cells of a pane's title before its own text: `─[1]─`.
const NUMBER_WIDTH: u16 = 5;

/// The name of an open tab.
fn active(name: &str, color: Color) -> Span<'_> {
    name.fg(color).bold()
}

/// The names of a pane's tabs, with the open one standing out.
fn tabs<'a>(
    names: impl IntoIterator<Item = &'a str>,
    current: usize,
    color: Color,
) -> Vec<Span<'a>> {
    let mut spans = Vec::new();
    for (index, name) in names.into_iter().enumerate() {
        if index > 0 {
            spans.push(BETWEEN_TABS.into());
        }
        spans.push(if index == current {
            active(name, color)
        } else {
            name.into()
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

/// A numbered pane, with the border running between the parts of its title:
/// `╭─[1]─Services 13/16─failed───╮`.
fn pane(number: u8, parts: Vec<Vec<Span<'_>>>, border: Style) -> Block<'_> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_stays_on_the_track_and_shows_the_ends() {
        for track in 2..40 {
            for total in 2..120 {
                for height in 1..total {
                    let mut last = 0;
                    for top in 0..=total - height {
                        let thumb = thumb(track, top..top + height, total);
                        assert!(!thumb.is_empty() && thumb.end <= track);
                        assert!(thumb.start >= last, "moves one way");
                        last = thumb.start;
                        if top == 0 {
                            assert_eq!(thumb.start, 0);
                        } else if top + height == total {
                            assert_eq!(thumb.end, track);
                        } else if track - thumb.len() > 1 {
                            assert!(thumb.start > 0 && thumb.end < track);
                        }
                    }
                }
            }
        }
    }
}
