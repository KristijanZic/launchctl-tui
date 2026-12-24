use std::collections::VecDeque;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::Line,
    widgets::{Paragraph, Wrap},
};

use crate::{
    launchd::logs::{self, Level, LogTarget},
    tui::{
        app::{App, Pane},
        logs::{LogRow, LogView, full_text},
    },
};

use super::{
    accent, border, draw_search, pane, tab_areas, tabs,
    wrap::{self, breaks},
};

/// The most rows one log line may take, so a huge line can't fill the pane.
const MAX_ROWS: usize = 20;

pub fn draw(frame: &mut Frame, area: Rect, app: &mut App) {
    let border = border(app, Pane::Logs);
    let accent = accent(app, Pane::Logs);
    let logs = &mut app.logs;
    let mut title = vec!["Logs: ".into()];
    title.extend(tabs(
        logs.sources.iter().map(|(name, _)| *name),
        logs.choice,
        accent,
    ));
    app.areas.logs = area;
    app.areas.log_tabs = tab_areas(area, 6, logs.sources.iter().map(|(name, _)| *name));
    let status = if logs.follow {
        "following─"
    } else {
        "paused─"
    };
    let block =
        pane(3, vec![title], border).title_top(Line::from(status).style(border).right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let inner = draw_search(frame, area, inner, app, Pane::Logs);
    let logs = &mut app.logs;
    logs.height = usize::from(inner.height).max(1);
    logs.rows.clear();
    if inner.is_empty() {
        return;
    }

    if logs.count() == 0 {
        logs.shown = 0..0;
        let message = Paragraph::new(empty_message(logs))
            .wrap(Wrap { trim: true })
            .dark_gray();
        return frame.render_widget(message, inner);
    }
    app.areas.log_text = inner;
    let rows = visible(logs, inner.width.into());
    let (rows, lines): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    logs.rows = rows;
    frame.render_widget(Paragraph::new(lines), inner);
}

type Laid = (LogRow, Line<'static>);

/// Lay out only the lines that fit, and note which ones they are.
fn visible(logs: &mut LogView, width: usize) -> Vec<Laid> {
    let count = logs.count();
    if !logs.follow {
        let top = logs.top.min(count - 1);
        let mut rows = Vec::new();
        for index in top..count {
            let mut laid = layout(logs, index, width);
            if index == top {
                logs.hidden = logs.hidden.min(laid.len() - 1);
                laid.drain(..logs.hidden);
            }
            rows.extend(laid);
            if rows.len() >= logs.height {
                let fits = rows.len() == logs.height;
                rows.truncate(logs.height);
                logs.top = top;
                logs.shown = top..index + usize::from(fits);
                return rows;
            }
        }
        // Too few lines below `top` to fill the pane, so align to the end.
    }
    let mut rows = VecDeque::new();
    let mut first = count;
    while first > 0 && rows.len() < logs.height {
        first -= 1;
        for row in layout(logs, first, width).into_iter().rev() {
            rows.push_front(row);
        }
    }
    logs.hidden = rows.len().saturating_sub(logs.height);
    logs.top = first;
    logs.shown = first..count;
    rows.into_iter().skip(logs.hidden).collect()
}

fn layout(logs: &LogView, index: usize, width: usize) -> Vec<Laid> {
    let line = logs.line(index);
    let base = match line.level {
        Level::Normal => Style::new(),
        Level::Quiet => Style::new().dim(),
        Level::Error => Style::new().red(),
        Level::Marker => Style::new().yellow().italic(),
    };
    let time = line
        .time
        .as_ref()
        .map_or(0, |time| time.chars().count() + 1);
    let mut runs = line.text.runs.iter().peekable();
    // Style runs count bytes of the text alone.
    let mut byte = 0;
    let selected = logs.selected();
    let matched = logs.matched(line);
    let chars: Vec<(char, Style)> = full_text(line)
        .enumerate()
        .map(|(position, c)| {
            let mut style = Style::new().dark_gray();
            if position >= time {
                while runs.next_if(|(range, _)| range.end <= byte).is_some() {}
                style = match runs.peek() {
                    Some((range, style)) if range.contains(&byte) => base.patch(convert(style)),
                    _ => base,
                };
                byte += c.len_utf8();
            }
            if matched.iter().any(|range| range.contains(&position)) {
                style = style.cyan().bold().underlined();
            }
            let spot = (index, position);
            if selected.is_some_and(|(from, to)| from <= spot && spot <= to) {
                style = style.reversed();
            }
            (c, style)
        })
        .collect();
    breaks(&chars, width, MAX_ROWS)
        .into_iter()
        .map(|range| {
            let text = wrap::line(&chars[range.clone()]);
            let row = LogRow {
                line: index,
                chars: range,
            };
            (row, text)
        })
        .collect()
}

fn convert(style: &logs::Style) -> Style {
    let mut converted = Style::new();
    converted.fg = style.color.map(|color| match color {
        logs::Color::Indexed(index) => Color::Indexed(index),
        logs::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    });
    for (on, modifier) in [
        (style.bold, Modifier::BOLD),
        (style.dim, Modifier::DIM),
        (style.underline, Modifier::UNDERLINED),
    ] {
        if on {
            converted = converted.add_modifier(modifier);
        }
    }
    converted
}

fn empty_message(logs: &LogView) -> String {
    if !logs.lines.is_empty() {
        return "No lines match. Press Esc to clear.".into();
    }
    match (logs.target(), &logs.problem) {
        (None, _) => "No service selected.".into(),
        (_, Some(problem)) => problem.clone(),
        (_, None) if !logs.caught_up => "Loading…".into(),
        (Some(LogTarget::File(path)), None) => format!("{} is empty.", path.display()),
        (Some(LogTarget::Unified(predicate)), None) => format!(
            "Nothing in the unified log in the last 5 minutes. New entries will appear here.\n\n\
             Programs that only print to stdout don't show up unless the plist sets \
             StandardOutPath.\n\nFilter: {predicate}"
        ),
    }
}
