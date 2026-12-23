use ratatui::{
    style::Style,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthChar;

/// Break styled characters into lines of at most `width` cells, stopping after
/// `max_lines`. Always returns at least one line.
pub fn wrap(
    chars: impl IntoIterator<Item = (char, Style)>,
    width: usize,
    max_lines: usize,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut run = String::new();
    let mut run_style = Style::new();
    let mut used = 0;
    for (c, style) in chars {
        let cells = c.width().unwrap_or(0);
        if used + cells > width && used > 0 {
            spans.push(Span::styled(std::mem::take(&mut run), run_style));
            lines.push(Line::from(std::mem::take(&mut spans)));
            used = 0;
            if lines.len() >= max_lines {
                return lines;
            }
        }
        if style != run_style && !run.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut run), run_style));
        }
        run_style = style;
        run.push(c);
        used += cells;
    }
    spans.push(Span::styled(run, run_style));
    lines.push(Line::from(spans));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(input: &str, width: usize, max: usize) -> Vec<String> {
        wrap(input.chars().map(|c| (c, Style::new())), width, max)
            .iter()
            .map(Line::to_string)
            .collect()
    }

    #[test]
    fn wraps_by_cells_not_characters() {
        assert_eq!(text("abcdef", 4, 9), ["abcd", "ef"]);
        assert_eq!(text("abcd", 4, 9), ["abcd"]);
        assert_eq!(text("日本語", 4, 9), ["日本", "語"]);
        assert_eq!(text("", 4, 9), [""]);
        assert_eq!(text("abcdef", 2, 2), ["ab", "cd"]);
        assert_eq!(text("日本", 1, 9), ["日", "本"]);
    }
}
