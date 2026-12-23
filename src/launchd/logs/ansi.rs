//! Turns ANSI-coloured output into plain text plus style runs, so escape
//! sequences from a service can never reach the user's terminal.

use std::ops::Range;

use vte::{Params, Parser, Perform};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    Indexed(u8),
    Rgb(u8, u8, u8),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub color: Option<Color>,
    pub bold: bool,
    pub dim: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StyledText {
    pub text: String,
    /// Styled byte ranges of `text`, in order and not overlapping.
    pub runs: Vec<(Range<usize>, Style)>,
}

impl StyledText {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            runs: Vec::new(),
        }
    }

    pub fn parse(input: &str) -> Self {
        if !input.contains(|c: char| c.is_control()) {
            return Self::plain(input);
        }
        let mut writer = Writer::default();
        Parser::new().advance(&mut writer, input.as_bytes());
        writer.end_run();
        writer.output
    }
}

#[derive(Default)]
struct Writer {
    output: StyledText,
    style: Style,
    run_start: usize,
}

impl Writer {
    fn end_run(&mut self) {
        let end = self.output.text.len();
        if self.style != Style::default() && end > self.run_start {
            self.output.runs.push((self.run_start..end, self.style));
        }
        self.run_start = end;
    }

    fn apply(&mut self, params: &Params) {
        let mut codes = params.iter().flatten().copied();
        while let Some(code) = codes.next() {
            let style = &mut self.style;
            match code {
                0 => *style = Style::default(),
                1 => style.bold = true,
                2 => style.dim = true,
                4 => style.underline = true,
                22 => (style.bold, style.dim) = (false, false),
                24 => style.underline = false,
                30..=37 => style.color = Some(Color::Indexed(code as u8 - 30)),
                90..=97 => style.color = Some(Color::Indexed(code as u8 - 90 + 8)),
                38 => style.color = extended(&mut codes),
                // Backgrounds are ignored, but their arguments must be read.
                48 => {
                    extended(&mut codes);
                }
                39 => style.color = None,
                _ => {}
            }
        }
    }
}

fn extended(codes: &mut impl Iterator<Item = u16>) -> Option<Color> {
    let mut byte = || codes.next().map(|code| code as u8);
    match byte()? {
        5 => Some(Color::Indexed(byte()?)),
        2 => Some(Color::Rgb(byte()?, byte()?, byte()?)),
        _ => None,
    }
}

impl Perform for Writer {
    fn print(&mut self, c: char) {
        self.output.text.push(c);
    }

    fn execute(&mut self, byte: u8) {
        if byte == b'\t' {
            self.output.text.push_str("    ");
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        if action == 'm' && intermediates.is_empty() {
            self.end_run();
            self.apply(params);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_become_runs() {
        let parsed = StyledText::parse("a \x1b[1;31mbad\x1b[0m \x1b[38;5;200mx\x1b[39my");
        assert_eq!(parsed.text, "a bad xy");
        let red = Style {
            color: Some(Color::Indexed(1)),
            bold: true,
            ..Style::default()
        };
        assert_eq!(parsed.runs[0], (2..5, red));
        assert_eq!(parsed.runs[1].0, 6..7);
        assert_eq!(parsed.runs[1].1.color, Some(Color::Indexed(200)));
    }

    #[test]
    fn nothing_that_controls_the_terminal_survives() {
        let hostile = "\x1b]0;title\x07\x1b[2J\x1b[Hhi\r\x08\tthere\x1b]52;c;eA==\x07\x1b";
        assert_eq!(StyledText::parse(hostile).text, "hi    there");
    }
}
