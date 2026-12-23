use ratatui::{
    style::{Style, Stylize},
    text::Line,
};

use crate::launchd::model::Service;

use super::wrap::wrap;

/// The plist's XML, lightly highlighted.
pub fn lines(
    service: &Service,
    text: Option<&Result<String, String>>,
    width: usize,
) -> Vec<Line<'static>> {
    let Some(plist) = &service.plist else {
        return vec![
            Line::from("This job was submitted at runtime, so it has no plist.").dark_gray(),
        ];
    };
    let text = match text {
        None => return vec![Line::from("Loading…").dark_gray()],
        Some(Err(error)) => return vec![Line::from(error.clone()).red()],
        Some(Ok(text)) => text,
    };
    let mut lines = Vec::new();
    if let Err(error) = &plist.info {
        lines.extend(wrap(
            error.chars().map(|c| (c, Style::new().red())),
            width,
            usize::MAX,
        ));
    } else if plist.info.as_ref().is_ok_and(|info| info.binary) {
        lines.push(Line::from("Binary plist, shown as XML").dark_gray());
    }
    for line in text.lines() {
        // Tabs have no fixed width in a terminal cell grid.
        let line = line.replace('\t', "    ");
        lines.extend(wrap(highlight(&line), width, usize::MAX));
    }
    lines
}

/// Dim the tags and pick out the keys.
fn highlight(line: &str) -> Vec<(char, Style)> {
    let mut styled = Vec::with_capacity(line.len());
    let mut in_tag = false;
    for (index, c) in line.char_indices() {
        if c == '<' {
            in_tag = true;
        }
        let style = if in_tag {
            Style::new().dark_gray()
        } else if line[..index].ends_with("<key>")
            || (line[..index].contains("<key>") && !line[..index].contains("</key>"))
        {
            Style::new().cyan()
        } else {
            Style::new()
        };
        styled.push((c, style));
        if c == '>' {
            in_tag = false;
        }
    }
    styled
}
