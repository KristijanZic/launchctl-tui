use std::collections::VecDeque;

use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style, Stylize},
    text::Line,
    widgets::{Paragraph, Wrap},
};

use crate::{
    launchd::logs::{self, Level, LogLine, LogTarget},
    tui::{
        app::{App, Pane},
        logs::LogView,
    },
};

use super::{pane, tabs, wrap::wrap};

/// The most rows one log line may take, so a huge line can't fill the pane.
const MAX_ROWS: usize = 20;

pub fn draw(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.focus == Pane::Logs;
    let logs = &mut app.logs;
    let mut title = vec![" Logs:".into()];
    title.extend(tabs(
        logs.sources.iter().map(|(name, _)| *name),
        logs.choice,
    ));
    let status = if logs.follow {
        " following "
    } else {
        " paused "
    };
    let block = pane(title, focused).title_top(Line::from(status).dark_gray().right_aligned());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    logs.height = usize::from(inner.height).max(1);
    if inner.is_empty() {
        return;
    }

    if logs.lines.is_empty() {
        logs.shown = 0..0;
        let message = Paragraph::new(empty_message(logs))
            .wrap(Wrap { trim: true })
            .dark_gray();
        return frame.render_widget(message, inner);
    }
    frame.render_widget(Paragraph::new(visible(logs, inner.width.into())), inner);
}

/// Lay out only the lines that fit, and note which ones they are.
fn visible(logs: &mut LogView, width: usize) -> Vec<Line<'static>> {
    let count = logs.lines.len();
    if !logs.follow {
        let top = logs.top.min(count - 1);
        let mut rows = Vec::new();
        for (index, line) in logs.lines.iter().enumerate().skip(top) {
            let wrapped = layout(line, width);
            let fits = rows.len() + wrapped.len() <= logs.height;
            rows.extend(wrapped);
            if !fits || rows.len() == logs.height {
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
        for row in layout(&logs.lines[first], width).into_iter().rev() {
            rows.push_front(row);
        }
    }
    let hidden = rows.len().saturating_sub(logs.height);
    logs.top = first;
    logs.shown = first..count;
    rows.into_iter().skip(hidden).collect()
}

fn layout(line: &LogLine, width: usize) -> Vec<Line<'static>> {
    let base = match line.level {
        Level::Normal => Style::new(),
        Level::Quiet => Style::new().dim(),
        Level::Error => Style::new().red(),
        Level::Marker => Style::new().yellow().italic(),
    };
    let time = line.time.iter().flat_map(|time| time.chars());
    let time = time
        .chain(line.time.as_ref().map(|_| ' '))
        .map(|c| (c, Style::new().dark_gray()));
    let mut runs = line.text.runs.iter().peekable();
    let text = line.text.text.char_indices().map(move |(index, c)| {
        while runs.next_if(|(range, _)| range.end <= index).is_some() {}
        let style = match runs.peek() {
            Some((range, style)) if range.contains(&index) => base.patch(convert(style)),
            _ => base,
        };
        (c, style)
    });
    wrap(time.chain(text), width, MAX_ROWS)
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
