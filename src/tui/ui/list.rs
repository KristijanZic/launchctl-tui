use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout, Margin, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Cell, Paragraph, Row, Table},
};

use crate::{
    launchd::model::{LastExit, Service, Source, State},
    tui::app::{App, Pane},
};

use super::{accent, active, border, draw_search, pane, state_glyph};

/// Below this width only the most useful columns are shown.
const COMPACT: u16 = 44;

pub fn draw(frame: &mut Frame, area: Rect, app: &mut App) {
    let total = app.rows.len();
    let position = format!("{} of {total}─", total.min(app.cursor + 1));
    let block = pane(1, title(app), border(app, Pane::List))
        .title_bottom(Line::from(position).right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.areas.list = area;
    let inner = draw_search(frame, area, inner, app, Pane::List);

    let [header, body] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(inner);
    let height = usize::from(body.height).max(1);
    // A smaller list must not lose a selection that was in view.
    app.reveal |= height != app.list_height && app.cursor_in_view();
    app.list_height = height;
    // No blank tail.
    app.offset = app.offset.min(app.rows.len().saturating_sub(height));
    if std::mem::take(&mut app.reveal) {
        // Scroll just far enough to show the cursor.
        let lowest = (app.cursor + 1).saturating_sub(height);
        app.offset = app.offset.clamp(lowest, app.cursor);
    }

    // Keep the text off the edges of the highlight, which fills the row.
    let padded = |area: Rect| area.inner(Margin::new(1, 0));

    if app.rows.is_empty() {
        let message = Paragraph::new(empty_message(app)).dark_gray();
        return frame.render_widget(message, padded(inner));
    }

    app.areas.rows = body;
    app.areas.first_row = app.offset;
    // On a narrow screen, spend the width on the label.
    let compact = inner.width < COMPACT;
    let widths: &[u16] = if compact { &[3, 6] } else { &[4, 3, 6, 4] };
    let label_width = usize::from(padded(inner).width).saturating_sub(
        2 + widths
            .iter()
            .map(|width| usize::from(*width) + 1)
            .sum::<usize>(),
    );
    let widths: Vec<Constraint> = [Constraint::Length(1), Constraint::Fill(1)]
        .into_iter()
        .chain(widths.iter().map(|&width| Constraint::Length(width)))
        .collect();
    let columns = |glyph, label, domain, disabled, pid, exit| {
        Row::new(if compact {
            vec![glyph, label, disabled, pid]
        } else {
            vec![glyph, label, domain, disabled, pid, exit]
        })
    };
    let titles = columns(
        "".into(),
        "Label".into(),
        "Dom".into(),
        "".into(),
        right("PID"),
        right("Exit"),
    );
    frame.render_widget(
        Table::new([titles], widths.clone()).dark_gray(),
        padded(header),
    );

    // Only build the rows that are on screen.
    let rows = app
        .rows
        .iter()
        .enumerate()
        .skip(app.offset)
        .take(height)
        .map(|(index, row)| {
            let service = &app.services[row.service];
            let mut glyph = state_glyph(service.state());
            if index == app.cursor {
                // Reversing swaps the two colours, so swapping them first keeps
                // the state's own. Grey is hard to see there, so it goes dark.
                let color = glyph.style.fg.filter(|color| *color != Color::DarkGray);
                glyph.style = Style {
                    bg: color,
                    ..Style::new()
                };
            }
            columns(
                glyph.into(),
                label(service, &row.matched, label_width).into(),
                service.id.domain.short().into(),
                if service.disabled { "off" } else { "" }.yellow().into(),
                right(service.pid().map_or("-".into(), |pid| pid.to_string())),
                right(service.last_exit().map_or("-".into(), LastExit::to_string)),
            )
        });
    frame.render_widget(Table::new(rows, widths), padded(body));

    let row = app.cursor.checked_sub(app.offset);
    if let Some(row) = row.filter(|row| *row < usize::from(body.height)) {
        let row = Rect::new(body.x, body.y + row as u16, body.width, 1);
        frame.buffer_mut().set_style(row, Style::new().reversed());
    }
}

fn right(text: impl Into<Line<'static>>) -> Cell<'static> {
    Cell::from(text.into().alignment(Alignment::Right))
}

/// The name and count, then whatever narrows the list.
fn title(app: &App) -> Vec<Vec<Span<'static>>> {
    let count = format!(" {}/{}", app.rows.len(), app.services.len());
    let mut parts = vec![vec![
        active("Services", accent(app, Pane::List)),
        count.into(),
    ]];
    if !app.filters.is_empty() {
        let names: Vec<_> = app.filters.iter().map(|filter| filter.name()).collect();
        parts.push(vec![names.join(",").into()]);
    }
    let default = |source: &Source| !source.hidden_by_default();
    let usual = app.sources.iter().filter(|source| default(source)).count();
    if usual < Source::ALL.iter().filter(|source| default(source)).count() {
        parts.push(vec!["some sources".into()]);
    }
    parts
}

fn empty_message(app: &App) -> &'static str {
    if !app.loaded {
        "Loading services…"
    } else if !app.query.is_empty() || !app.filters.is_empty() {
        "Nothing matches. Press Esc to clear."
    } else if app.sources.len() < Source::ALL.len() {
        "No services here. Press a to show Apple's, or f to filter."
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
