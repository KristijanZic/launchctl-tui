use ratatui::{
    Frame,
    layout::{Position, Rect, Size},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{
    launchd::{
        model::{LastExit, Runtime, Service, State},
        parse::Inspection,
        plist::KeepAlive,
    },
    tui::app::{App, Pane},
};

use super::{accent, border, pane, plist, state_glyph, tab_areas, tabs};

/// Width of the name column.
const NAMES: usize = 11;

pub fn draw(frame: &mut Frame, area: Rect, app: &mut App) {
    let names = ["Details", "Plist"];
    let title = tabs(
        names,
        usize::from(app.show_plist),
        accent(app, Pane::Details),
    );
    app.areas.details = area;
    app.areas.details_tabs = tab_areas(area, 0, names);
    let mut values = Vec::new();
    let block = pane(2, vec![title], border(app, Pane::Details));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let lines = match app.selected() {
        Some(service) if app.show_plist => {
            plist::lines(service, app.selected_plist_text(), inner.width.into())
        }
        Some(service) => {
            let mut fields = Fields::new(inner.width.into());
            describe(&mut fields, service, app.selected_details());
            values = fields.values;
            fields.lines
        }
        None => Vec::new(),
    };
    app.details_height = inner.height.into();
    app.details_lines = lines.len();
    app.details_scroll = app
        .details_scroll
        .min(lines.len().saturating_sub(app.details_height));
    // Clicking a value copies all of it, whichever of its rows is hit.
    for (line, value) in values {
        let Some(row) = line
            .checked_sub(app.details_scroll)
            .filter(|row| *row < app.details_height)
        else {
            continue;
        };
        let left = NAMES as u16 + 1;
        let area = Rect::from((
            Position::new(inner.x + left, inner.y + row as u16),
            Size::new(inner.width.saturating_sub(left), 1),
        ));
        app.areas.fields.push((area, value));
    }
    let visible: Vec<Line> = lines
        .into_iter()
        .skip(app.details_scroll)
        .take(app.details_height)
        .collect();
    frame.render_widget(Paragraph::new(visible), inner);
}

fn describe(fields: &mut Fields, service: &Service, details: Option<&Result<Inspection, String>>) {
    let info = service
        .plist
        .as_ref()
        .and_then(|plist| plist.info.as_ref().ok());
    let live = details.and_then(|details| details.as_ref().ok());

    fields.add("Target", &service.id.to_string());
    // Such as "spawn scheduled", when launchd is holding back a restart.
    let unusual = live
        .and_then(|live| live.state.as_deref())
        .filter(|state| !matches!(*state, "running" | "not running"));
    fields.state(service.state(), unusual);
    if let Some(pid) = service.pid() {
        fields.add("PID", &pid.to_string());
    }
    if let Runtime::Loaded { last_exit, .. } = &service.runtime {
        fields.add("Last exit", &exit_text(last_exit, live));
    }
    if let Some(live) = live {
        fields.maybe("Runs", live.runs.as_deref());
        fields.maybe("Started by", live.reason.as_deref());
    }
    fields.add("Enabled", enabled_text(service));
    fields.add("Source", service.source.describe());

    let path = service
        .plist
        .as_ref()
        .map(|plist| plist.path.display().to_string())
        .or_else(|| live?.path.clone());
    fields.maybe("Path", path.as_deref());
    for other in &service.shadowed {
        fields.styled(
            "Shadowed",
            &format!("{} has the same label", other.display()),
            Style::new().yellow(),
        );
    }
    if let Some(Err(error)) = service.plist.as_ref().map(|plist| &plist.info) {
        fields.styled("Plist error", error, Style::new().red());
    }
    if let Some(Err(error)) = details {
        fields.styled("Details", error, Style::new().yellow());
    }

    fields.gap();
    let program = live
        .and_then(|live| live.program.as_deref())
        .or_else(|| info?.program.as_deref());
    fields.maybe("Program", program);
    let arguments = live
        .map(|live| &live.arguments)
        .filter(|arguments| !arguments.is_empty())
        .or_else(|| Some(&info?.arguments));
    for (index, argument) in arguments.into_iter().flatten().enumerate() {
        fields.add(if index == 0 { "Arguments" } else { "" }, argument);
    }

    if let Some(info) = info {
        fields.gap();
        fields.add("RunAtLoad", if info.run_at_load { "yes" } else { "no" });
        match &info.keep_alive {
            KeepAlive::No => fields.add("KeepAlive", "no"),
            KeepAlive::Always => fields.add("KeepAlive", "yes"),
            KeepAlive::When(conditions) => {
                fields.add("KeepAlive", &format!("when {}", conditions.join(", ")));
            }
        }
        for (index, entry) in info.schedule.iter().enumerate() {
            fields.add(if index == 0 { "Schedule" } else { "" }, entry);
        }
        if !info.session_types.is_empty() {
            fields.add("Sessions", &info.session_types.join(", "));
        }
    }
    let stdout = live
        .and_then(|live| live.stdout.as_deref())
        .or_else(|| info?.stdout.as_deref());
    let stderr = live
        .and_then(|live| live.stderr.as_deref())
        .or_else(|| info?.stderr.as_deref());
    fields.maybe("Stdout", stdout);
    fields.maybe("Stderr", stderr);
}

/// Prefer launchd's wording, which may name the signal or error.
fn exit_text(last_exit: &LastExit, live: Option<&Inspection>) -> String {
    if let Some(text) = live.and_then(|live| live.last_exit.as_deref()) {
        return text.trim_matches(['(', ')']).to_owned();
    }
    match last_exit {
        LastExit::Never => "never exited".into(),
        LastExit::Code(code) => code.to_string(),
        LastExit::Signal(signal) => format!("signal {signal}"),
        LastExit::Unknown(raw) => format!("not reported {raw}"),
    }
}

fn enabled_text(service: &Service) -> &'static str {
    match (service.disabled, service.overridden) {
        (false, false) => "yes",
        (false, true) => "yes (set with launchctl)",
        (true, false) => "no (disabled in the plist)",
        (true, true) => "no (set with launchctl)",
    }
}

/// Builds aligned "name  value" lines, wrapping long values.
struct Fields {
    width: usize,
    lines: Vec<Line<'static>>,
    /// The whole value behind each line that shows part of one.
    values: Vec<(usize, String)>,
}

impl Fields {
    fn new(width: usize) -> Self {
        Self {
            width: width.saturating_sub(NAMES + 1).max(1),
            lines: Vec::new(),
            values: Vec::new(),
        }
    }

    fn gap(&mut self) {
        self.lines.push(Line::default());
    }

    fn state(&mut self, state: State, unusual: Option<&str>) {
        self.lines.push(Line::from(vec![
            name("State"),
            state_glyph(state),
            Span::from(format!(" {}", state.describe())),
            unusual.map_or(Span::default(), |unusual| format!(", {unusual}").yellow()),
        ]));
    }

    fn maybe(&mut self, label: &str, value: Option<&str>) {
        if let Some(value) = value {
            self.add(label, value);
        }
    }

    fn add(&mut self, label: &str, value: &str) {
        self.styled(label, value, Style::new());
    }

    fn styled(&mut self, label: &str, value: &str, style: Style) {
        let mut label = label;
        for text in value.lines() {
            // Break anywhere: these are mostly paths, which have no spaces.
            let chars: Vec<char> = text.chars().collect();
            for chunk in chars.chunks(self.width) {
                let chunk: String = chunk.iter().collect();
                self.values.push((self.lines.len(), value.to_owned()));
                self.lines
                    .push(Line::from(vec![name(label), Span::styled(chunk, style)]));
                label = "";
            }
        }
    }
}

fn name(text: &str) -> Span<'static> {
    format!("{text:<NAMES$} ").dark_gray()
}
