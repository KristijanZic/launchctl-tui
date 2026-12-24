use std::ops::Range;

use ratatui::{
    style::Style,
    text::{Line, Span},
};
use unicode_width::UnicodeWidthChar;

/// Where to break characters into rows of at most `width` cells, up to
/// `max_rows`. Always returns at least one row.
pub fn breaks(chars: &[(char, Style)], width: usize, max_rows: usize) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut start = 0;
    let mut used = 0;
    for (index, (c, _)) in chars.iter().enumerate() {
        let cells = c.width().unwrap_or(0);
        if used + cells > width && used > 0 {
            rows.push(start..index);
            if rows.len() >= max_rows {
                return rows;
            }
            start = index;
            used = 0;
        }
        used += cells;
    }
    rows.push(start..chars.len());
    rows
}

/// Join characters into as few spans as their styles allow.
pub fn line(chars: &[(char, Style)]) -> Line<'static> {
    chars
        .chunk_by(|(_, a), (_, b)| a == b)
        .map(|run| Span::styled(run.iter().map(|(c, _)| c).collect::<String>(), run[0].1))
        .collect()
}

/// Break styled characters into lines.
pub fn wrap(chars: impl IntoIterator<Item = (char, Style)>, width: usize) -> Vec<Line<'static>> {
    let chars: Vec<_> = chars.into_iter().collect();
    breaks(&chars, width, usize::MAX)
        .into_iter()
        .map(|row| line(&chars[row]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(input: &str, width: usize, max: usize) -> Vec<String> {
        let chars: Vec<_> = input.chars().map(|c| (c, Style::new())).collect();
        breaks(&chars, width, max)
            .into_iter()
            .map(|row| line(&chars[row]).to_string())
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
