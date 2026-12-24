use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Padding, Paragraph},
};

use crate::{
    cli::Filter,
    launchd::model::Source,
    tui::{
        app::App,
        keymap::{self, BINDINGS, Command},
        modal::{Dialog, Filters, Help, Menu, Modal, Toast},
    },
};

use super::{ACTIVE, SEARCHING, active, draw_separator, draw_thumb, prompt, wrap::wrap};

/// Widest text inside a box.
const TEXT: u16 = 68;
/// Least width of the text in the menu, so that explanations stay short.
const MENU: usize = 48;

/// Draw whatever covers the panes.
pub fn draw(frame: &mut Frame, area: Rect, app: &mut App) {
    // Taken out while drawing, which also needs the rest of the app.
    if let Some(mut modal) = app.modal.take() {
        match &mut modal {
            Modal::Menu(menu) => draw_menu(frame, area, menu, app),
            Modal::Dialog(dialog) => draw_dialog(frame, area, dialog, app),
            Modal::Filters(filters) => draw_filters(frame, area, filters, app),
            Modal::Help(help) => draw_help(frame, area, help, app),
        }
        app.modal = Some(modal);
    }
    if let Some(toast) = &app.toast {
        draw_toast(frame, area, toast);
    }
}

/// A box of lines, some of which can be picked.
struct Picker<'a> {
    title: &'a str,
    color: Color,
    /// Stays in place below a separator when the rest scrolls.
    footer: Option<Line<'a>>,
    /// The least width and lines, so that filtering doesn't resize the box.
    least: (usize, usize),
    /// Each line, with its index if it can be picked.
    lines: Vec<(Option<usize>, Line<'a>)>,
    /// The picked line to highlight.
    cursor: Option<usize>,
    /// Lines to skip, if that keeps the cursor in view.
    scroll: usize,
    /// Scroll as asked even if the cursor goes out of view.
    free: bool,
}

impl Picker<'_> {
    /// Returns how many lines were skipped.
    fn draw(self, frame: &mut Frame, area: Rect, app: &mut App) -> usize {
        let total = self.lines.len();
        let below = if self.footer.is_some() { 2 } else { 0 };
        let inner = usize::from(area.height).saturating_sub(2).max(1);
        let inner = inner.min(total.max(self.least.1));
        let room = inner.saturating_sub(below).max(1);
        let hidden = total.saturating_sub(room);
        let current = self
            .lines
            .iter()
            .position(|(index, _)| index.is_some() && *index == self.cursor);
        let skip = match current {
            Some(line) if !self.free => {
                // Show the headings right above it as well, if they fit.
                let above = self.lines[..line].iter().rev();
                let headings = above.take_while(|(index, _)| index.is_none()).count();
                let highest = line - headings;
                self.scroll
                    .min(highest)
                    .max((line + 1).saturating_sub(room))
            }
            _ => self.scroll,
        }
        .min(hidden);

        let widths = self.lines.iter().map(|(_, line)| line.width());
        let widest = widths.max().unwrap_or(0).max(self.least.0);
        let widest = widest.max(self.title.chars().count() + 2);
        let mut lines: Vec<Line> = Vec::new();
        let mut picks = Vec::new();
        for (row, (index, line)) in self.lines.into_iter().skip(skip).take(room).enumerate() {
            picks.extend(index.map(|index| (row, index)));
            lines.push(if index.is_some() && index == self.cursor {
                // All the way across, however short the text is.
                let rest = " ".repeat(widest.saturating_sub(line.width()));
                let mut line = line;
                line.push_span(rest);
                line.reversed()
            } else {
                line
            });
        }
        let (width, height) = (cells(widest + 4), cells(inner + 2));
        let area = area.centered(Constraint::Length(width), Constraint::Length(height));
        for (row, index) in picks {
            let entry = Rect::new(area.x, area.y + 1 + cells(row), area.width, 1);
            app.areas.entries.push((entry.intersection(area), index));
        }
        app.areas.modal = area;
        render(frame, area, self.title, lines, self.color);
        if let Some(footer) = self.footer
            && room + below <= inner
            && area.width > 4
        {
            let y = area.y + 1 + cells(room);
            draw_separator(frame, area, y, Style::new().fg(self.color).bold());
            let text = Rect::new(area.x + 2, y + 1, area.width - 4, 1);
            frame.render_widget(footer, text.intersection(area));
        }
        if hidden > 0 {
            let top = area.y + 1;
            let height = cells(room).min(area.bottom().saturating_sub(top + 1));
            let track = Rect::new(area.right().saturating_sub(1), top, 1, height);
            let style = Style::new().fg(self.color).bold();
            draw_thumb(frame, track, skip..skip + room, total, style);
        }
        skip
    }
}

/// What can be done to a service, and below it what the highlighted action does.
fn draw_menu(frame: &mut Frame, area: Rect, menu: &Menu, app: &mut App) {
    let Some(service) = app.selected() else {
        return;
    };
    let width = text_width(area);
    let title = service.id.label.clone();
    let lines: Vec<_> = Menu::COMMANDS
        .iter()
        .enumerate()
        .map(|(index, &command)| {
            let (name, problem) = Menu::entry(command, service);
            let key = keymap::keys_for(command);
            let line = match problem {
                None => Line::from(vec![format!("{key:1} ").cyan().bold(), name.into()]),
                Some(problem) => {
                    let text = format!("{key:1} {name:<11}{problem}");
                    Line::from(clip(&text, width)).dark_gray()
                }
            };
            (Some(index), line)
        })
        .collect();
    let widths = lines.iter().map(|(_, line): &(_, Line)| line.width());
    let widest = widths.max().unwrap_or(0).max(MENU);
    let widest = widest.max(title.chars().count() + 2).min(width);
    // The choices matter more than half an explanation.
    let below = about_height(Menu::COMMANDS, widest);
    let fits = cells(lines.len() + 2).saturating_add(below) <= area.height;
    let below = if fits { below } else { 0 };
    let [list, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(below)]).areas(area);
    let picker = Picker {
        title: &title,
        color: ACTIVE,
        footer: None,
        least: (widest, 0),
        lines,
        cursor: Some(menu.cursor),
        scroll: 0,
        free: false,
    };
    picker.draw(frame, list, app);
    draw_about(
        frame,
        Menu::COMMANDS[menu.cursor].about(),
        widest,
        below,
        app,
    );
}

fn draw_filters(frame: &mut Frame, area: Rect, filters: &Filters, app: &mut App) {
    let heading = |text: &'static str| (None, Line::from(text).dark_gray());
    let entry = |index: usize, on: bool, name: &str| {
        let mark = if on { "x" } else { " " };
        let mut name = name.to_owned();
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        (Some(index), Line::from(format!("[{mark}] {name}")))
    };
    let mut lines = vec![heading("State (none checked: all)")];
    for (index, filter) in Filter::ALL.into_iter().enumerate() {
        lines.push(entry(index, app.filters.contains(&filter), filter.name()));
    }
    lines.push(heading("Source"));
    for (index, source) in Source::ALL.into_iter().enumerate() {
        let index = index + Filter::ALL.len();
        lines.push(entry(
            index,
            app.sources.contains(&source),
            source.describe(),
        ));
    }
    let picker = Picker {
        title: "Filter",
        color: ACTIVE,
        footer: None,
        least: (0, 0),
        lines,
        cursor: Some(filters.cursor),
        scroll: 0,
        free: false,
    };
    picker.draw(frame, area, app);
}

/// The keybindings, with room below them to explain the highlighted one.
fn draw_help(frame: &mut Frame, area: Rect, help: &mut Help, app: &mut App) {
    let everything: Vec<usize> = (0..Help::entries().count()).collect();
    let color = if help.filter.is_some() {
        SEARCHING
    } else {
        ACTIVE
    };
    let everything = help_lines(&everything, color);
    let mut lines = help_lines(&help.found, color);
    if lines.is_empty() {
        lines.push((None, Line::from("No such keybinding").dark_gray()));
    }

    // Set aside room for the longest explanation, so that nothing jumps
    // around while moving. A small screen needs it for the list.
    let widest = everything.iter().map(|(_, line)| line.width()).max();
    let widest = widest.unwrap_or(0);
    let width = widest.min(text_width(area));
    let below = match area.height {
        0..14 => 0,
        height => about_height(BINDINGS.iter().map(|b| b.command), width).min(height / 2),
    };
    let [list, _] = Layout::vertical([Constraint::Fill(1), Constraint::Length(below)]).areas(area);
    let footer = help.filter.as_ref().map(|filter| {
        let label = "Filter ('@' for keybindings): ";
        prompt(label, filter, help.typing, width)
    });
    let picker = Picker {
        title: "Keybindings",
        color,
        footer,
        least: (widest, everything.len()),
        lines,
        cursor: Some(help.cursor),
        scroll: help.scroll,
        free: help.wheeled,
    };
    help.scroll = picker.draw(frame, list, app);

    let text = help.chosen().and_then(Command::about);
    draw_about(frame, text, width, below, app);
}

/// The height of a box for the longest explanation of these commands.
fn about_height(commands: impl IntoIterator<Item = Command>, width: usize) -> u16 {
    let about = commands.into_iter().filter_map(Command::about);
    let longest = about.map(|text| paragraph(text, width).len()).max();
    cells(longest.unwrap_or(0) + 2)
}

/// Explain what is highlighted in a box right below the popup, if there is
/// something to say and room was set aside.
fn draw_about(frame: &mut Frame, text: Option<&str>, width: usize, room: u16, app: &mut App) {
    let Some(text) = text.filter(|_| room > 2) else {
        return;
    };
    let mut lines = paragraph(text, width);
    lines.truncate(usize::from(room) - 2);
    let place = Rect {
        y: app.areas.modal.bottom(),
        height: cells(lines.len() + 2),
        ..app.areas.modal
    };
    render(frame, place, "", lines, Color::Reset);
    app.areas.about = place;
}

/// The given entries under the headings of their sections, each with its
/// position among them.
fn help_lines(found: &[usize], color: Color) -> Vec<(Option<usize>, Line<'static>)> {
    let mut lines = Vec::new();
    let mut section = "";
    let entries = Help::entries().enumerate();
    let entries = entries.filter(|(index, _)| found.contains(index));
    for (position, (_, entry)) in entries.enumerate() {
        if entry.section != section {
            if !section.is_empty() {
                lines.push((None, Line::default()));
            }
            // In the column of the descriptions, past the keys.
            let line = format!("{:5}  ─── ", "").fg(color);
            lines.push((None, Line::from(vec![line, active(entry.section, color)])));
            section = entry.section;
        }
        let keys = format!("{:>5}  ", entry.keys).cyan();
        lines.push((Some(position), Line::from(vec![keys, entry.help.into()])));
    }
    lines
}

fn draw_dialog(frame: &mut Frame, area: Rect, dialog: &Dialog, app: &mut App) {
    let width = text_width(area);
    let mut lines = Vec::new();
    for text in &dialog.text {
        lines.extend(paragraph(text, width));
    }
    if !dialog.commands.is_empty() {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        for command in &dialog.commands {
            let command = format!("$ {command}");
            lines.extend(wrap(
                command.chars().map(|c| (c, Style::new().cyan())),
                width,
            ));
        }
    }
    // On a small screen, lose text rather than the choices.
    let room = usize::from(area.height).saturating_sub(dialog.choices.len() + 3);
    lines.truncate(room);
    lines.push(Line::default());
    let mut lines: Vec<_> = lines.into_iter().map(|line| (None, line)).collect();
    for (index, choice) in dialog.choices.iter().enumerate() {
        let mut spans = vec![
            Span::from(format!("{} ", choice.key)).cyan().bold(),
            Span::from(choice.label),
        ];
        if index == 0 {
            spans.push(" (Enter)".dark_gray());
        }
        lines.push((Some(index), Line::from(spans)));
    }
    let picker = Picker {
        title: &dialog.title,
        color: ACTIVE,
        footer: None,
        least: (0, 0),
        lines,
        cursor: None,
        scroll: 0,
        free: false,
    };
    picker.draw(frame, area, app);
}

fn draw_toast(frame: &mut Frame, area: Rect, toast: &Toast) {
    let color = if toast.is_error {
        Color::Red
    } else {
        Color::Green
    };
    let mut lines = Vec::new();
    for text in toast.text.lines() {
        lines.extend(paragraph(text, text_width(area)));
    }
    let widest = lines.iter().map(Line::width).max().unwrap_or(0);
    let (width, height) = (cells(widest + 4), cells(lines.len() + 2));
    let bottom_right = Rect {
        x: area.right().saturating_sub(width),
        y: area.bottom().saturating_sub(height),
        width,
        height,
    };
    render(frame, bottom_right.intersection(area), "", lines, color);
}

/// A count of cells that may not fit in a `u16`.
fn cells(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

fn render(frame: &mut Frame, area: Rect, title: &str, lines: Vec<Line>, color: Color) {
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(color).bold())
        .padding(Padding::horizontal(1));
    if !title.is_empty() {
        // The border, and so its colour, runs into the title.
        let title = vec!["─".fg(color).bold(), title.fg(color).bold()];
        block = block.title(Line::from(title));
    }
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn text_width(area: Rect) -> usize {
    usize::from(area.width.saturating_sub(4).clamp(1, TEXT))
}

/// Wrap prose at spaces, breaking only words that can't fit on a line.
fn paragraph(text: &str, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let joined = Span::from(line.as_str()).width() + 1 + Span::from(word).width();
        if !line.is_empty() && joined > width {
            lines.push(Line::from(std::mem::take(&mut line)));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
        if Span::from(line.as_str()).width() > width {
            let mut parts = wrap(line.chars().map(|c| (c, Style::new())), width);
            line = parts.pop().map(|part| part.to_string()).unwrap_or_default();
            lines.extend(parts);
        }
    }
    lines.push(Line::from(line));
    lines
}

fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let kept: String = text.chars().take(width.saturating_sub(1)).collect();
    kept + "…"
}
