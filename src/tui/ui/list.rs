use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Cell, Paragraph, Row, Table},
};

use crate::{
    launchd::model::{LastExit, Service, State},
    tui::app::{App, Pane},
};

use super::{pane, state_glyph};

pub fn draw(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = pane(title(app), app.focus == Pane::List);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [header, body] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);
    let height = usize::from(body.height).max(1);
    app.list_height = height;
    // Scroll just far enough to keep the cursor visible, with no blank tail.
    app.offset = app
        .offset
        .min(app.rows.len().saturating_sub(height))
        .clamp((app.cursor + 1).saturating_sub(height), app.cursor);

    if app.rows.is_empty() {
        return frame.render_widget(Paragraph::new(empty_message(app)).dark_gray(), inner);
    }

    // State, label, domain, disabled, PID, exit.
    let widths = [
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(4),
        Constraint::Length(3),
        Constraint::Length(6),
        Constraint::Length(4),
    ];
    let label_width = usize::from(inner.width).saturating_sub(1 + 4 + 3 + 6 + 4 + 5);
    let titles = Row::new([
        Cell::from(""),
        Cell::from("Label"),
        Cell::from("Dom"),
        Cell::from(""),
        right("PID"),
        right("Exit"),
    ]);
    frame.render_widget(Table::new([titles], widths).dark_gray(), header);

    // Only build the rows that are on screen.
    let rows = app
        .rows
        .iter()
        .enumerate()
        .skip(app.offset)
        .take(height)
        .map(|(index, row)| {
            let service = &app.services[row.service];
            let style = if index == app.cursor {
                Style::new().reversed()
            } else {
                Style::new()
            };
            Row::new([
                Cell::from(state_glyph(service.state())),
                Cell::from(label(service, &row.matched, label_width)),
                Cell::from(service.id.domain.short()),
                Cell::from(if service.disabled { "off" } else { "" }.yellow()),
                right(service.pid().map_or("-".into(), |pid| pid.to_string())),
                right(service.last_exit().map_or("-".into(), LastExit::to_string)),
            ])
            .style(style)
        });
    frame.render_widget(Table::new(rows, widths), body);
}

fn right(text: impl Into<Line<'static>>) -> Cell<'static> {
    Cell::from(text.into().alignment(Alignment::Right))
}

fn title(app: &App) -> String {
    let mut title = format!(" Services {}/{} ", app.rows.len(), app.services.len());
    if !app.filters.is_empty() {
        let names: Vec<_> = app.filters.iter().map(|filter| filter.name()).collect();
        title += &format!("─ {} ", names.join(","));
    }
    if app.searching {
        title += &format!("─ /{}▏", app.query);
    } else if !app.query.is_empty() {
        title += &format!("─ /{} ", app.query);
    }
    title
}

fn empty_message(app: &App) -> &'static str {
    if !app.loaded {
        "Loading services…"
    } else if !app.query.is_empty() || !app.filters.is_empty() {
        "Nothing matches. Press Esc to clear."
    } else if !app.show_hidden {
        "No services of your own. Press a to show Apple's."
    } else {
        "No services found."
    }
}

/// The label, shortened to fit, with matched characters underlined.
fn label<'a>(service: &'a Service, matched: &[u32], width: usize) -> Line<'a> {
    let base = if service.state() == State::Unloaded {
        Style::new().dark_gray()
    } else {
        Style::new()
    };
    let label = service.id.label.as_str();
    let too_long = label.chars().count() > width;
    let keep = if too_long {
        width.saturating_sub(1)
    } else {
        usize::MAX
    };
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut run_matched = false;
    for (index, c) in label.chars().take(keep).enumerate() {
        let is_match = matched.binary_search(&(index as u32)).is_ok();
        if is_match != run_matched && !run.is_empty() {
            spans.push(styled(std::mem::take(&mut run), base, run_matched));
        }
        run_matched = is_match;
        run.push(c);
    }
    if too_long {
        run.push('…');
    }
    spans.push(styled(run, base, run_matched));
    Line::from(spans)
}

fn styled(text: String, base: Style, matched: bool) -> Span<'static> {
    let style = if matched {
        base.cyan().bold().underlined()
    } else {
        base
    };
    Span::styled(text, style)
}
