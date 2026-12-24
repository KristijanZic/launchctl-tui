use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Padding, Paragraph},
};

use crate::{
    launchd::model::Service,
    tui::{
        app::App,
        keymap,
        modal::{Dialog, Menu, Modal, Toast},
    },
};

use super::wrap::wrap;

/// Widest text inside a box.
const TEXT: u16 = 68;

/// Draw whatever covers the panes.
pub fn draw(frame: &mut Frame, area: Rect, app: &App) {
    match &app.modal {
        Some(Modal::Menu(menu)) => {
            if let Some(service) = app.selected() {
                draw_menu(frame, area, menu, service);
            }
        }
        Some(Modal::Dialog(dialog)) => draw_dialog(frame, area, dialog),
        None => {}
    }
    if let Some(toast) = &app.toast {
        draw_toast(frame, area, toast);
    }
}

fn draw_menu(frame: &mut Frame, area: Rect, menu: &Menu, service: &Service) {
    let width = text_width(area);
    let lines = Menu::COMMANDS
        .iter()
        .enumerate()
        .map(|(index, &command)| {
            let (name, problem) = Menu::entry(command, service);
            let key = keymap::keys_for(command).unwrap_or(" ");
            let mut line = match problem {
                None => Line::from(vec![format!("{key} ").cyan().bold(), name.into()]),
                Some(problem) => {
                    let text = format!("{key} {name:<11}{problem}");
                    Line::from(clip(&text, width)).dark_gray()
                }
            };
            if index == menu.cursor {
                line = line.reversed();
            }
            line
        })
        .collect();
    draw_box(frame, area, &service.id.label, lines, Color::Cyan);
}

fn draw_dialog(frame: &mut Frame, area: Rect, dialog: &Dialog) {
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
            let styled = format!("$ {command}")
                .chars()
                .map(|c| (c, Style::new().cyan()))
                .collect::<Vec<_>>();
            lines.extend(wrap(styled, width, usize::MAX));
        }
    }
    // On a small screen, lose text rather than the choices.
    let room = usize::from(area.height).saturating_sub(dialog.choices.len() + 3);
    lines.truncate(room);
    lines.push(Line::default());
    for (index, choice) in dialog.choices.iter().enumerate() {
        let mut spans = vec![
            Span::from(format!("{} ", choice.key)).cyan().bold(),
            Span::from(choice.label),
        ];
        if index == 0 {
            spans.push(" (Enter)".dark_gray());
        }
        lines.push(Line::from(spans));
    }
    draw_box(frame, area, &dialog.title, lines, Color::Yellow);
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
    let (width, height) = box_size(&lines, 0);
    let bottom_right = Rect {
        x: area.right().saturating_sub(width),
        y: area.bottom().saturating_sub(height),
        width,
        height,
    };
    render(frame, bottom_right.intersection(area), "", lines, color);
}

fn draw_box(frame: &mut Frame, area: Rect, title: &str, lines: Vec<Line>, color: Color) {
    let (width, height) = box_size(&lines, title.chars().count() + 2);
    let centered = area.centered(Constraint::Length(width), Constraint::Length(height));
    render(frame, centered, title, lines, color);
}

/// Size of a box around `lines`, with room for borders and padding.
fn box_size(lines: &[Line], title: usize) -> (u16, u16) {
    let widest = lines.iter().map(Line::width).max().unwrap_or(0).max(title);
    // Text is wrapped to fit, so neither can overflow in practice.
    let fit = |cells: usize| u16::try_from(cells).unwrap_or(u16::MAX);
    (fit(widest + 4), fit(lines.len() + 2))
}

fn render(frame: &mut Frame, area: Rect, title: &str, lines: Vec<Line>, color: Color) {
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(color)
        .padding(Padding::horizontal(1));
    if !title.is_empty() {
        block = block.title(Span::from(format!(" {title} ")).reset().bold());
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
            let mut parts = wrap(line.chars().map(|c| (c, Style::new())), width, usize::MAX);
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
