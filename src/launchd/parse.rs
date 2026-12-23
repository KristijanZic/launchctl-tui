//! Parsers for `launchctl print` output.
//!
//! Apple documents this output as "NOT API in any sense at all", so these
//! parsers rely only on indentation, skip whatever they don't recognise, and
//! never fail on an unfamiliar value.

use std::collections::HashMap;

use super::model::{Job, LastExit};

/// The top level of a `launchctl print` report. Nested blocks keep their raw
/// lines, so odd content inside one can't be mistaken for a top-level key.
#[derive(Debug, Default)]
pub struct Report<'a> {
    fields: HashMap<&'a str, &'a str>,
    sections: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Report<'a> {
    pub fn parse(text: &'a str) -> Self {
        let mut report = Self::default();
        let mut open: Option<(&str, Vec<&str>)> = None;
        for line in text.lines() {
            if let Some((_, lines)) = &mut open {
                if line == "\t}" {
                    let (key, lines) = open.take().expect("a section is open");
                    report.sections.entry(key).or_insert(lines);
                } else {
                    lines.push(line);
                }
                continue;
            }
            let Some(entry) = line.strip_prefix('\t').filter(|l| !l.starts_with('\t')) else {
                continue;
            };
            if let Some(key) = entry.strip_suffix(" = {") {
                open = Some((key, Vec::new()));
            } else if let Some((key, value)) = entry.split_once(" = ") {
                report.fields.entry(key).or_insert(value);
            }
        }
        // Keep a truncated final section rather than dropping it.
        if let Some((key, lines)) = open {
            report.sections.entry(key).or_insert(lines);
        }
        report
    }

    pub fn field(&self, key: &str) -> Option<&'a str> {
        self.fields.get(key).copied()
    }

    pub fn section(&self, key: &str) -> Option<&[&'a str]> {
        self.sections.get(key).map(Vec::as_slice)
    }
}

/// Jobs in `launchctl print <domain>`, or `None` if there is no `services`
/// section, which means the format changed.
pub fn domain_jobs(text: &str) -> Option<Vec<Job>> {
    let report = Report::parse(text);
    Some(
        report
            .section("services")?
            .iter()
            .filter_map(|line| job(line))
            .collect(),
    )
}

/// A line such as `     812      - \tcom.example.job`.
fn job(line: &str) -> Option<Job> {
    let (pid, rest) = line.trim().split_once(char::is_whitespace)?;
    let (status, label) = rest.trim_start().split_once(char::is_whitespace)?;
    let label = label.trim();
    if label.is_empty() {
        return None;
    }
    Some(Job {
        label: label.to_owned(),
        pid: pid.parse().ok().filter(|&pid| pid != 0),
        last_exit: exit_column(status),
    })
}

fn exit_column(status: &str) -> LastExit {
    match status.parse::<i32>() {
        Ok(code) if code < 0 => LastExit::Signal(-code),
        Ok(code) => LastExit::Code(code),
        Err(_) if status == "-" => LastExit::Never,
        Err(_) => LastExit::Unknown(status.to_owned()),
    }
}

/// Overrides from `launchctl print-disabled <domain>`: label to "is disabled".
pub fn disabled_overrides(text: &str) -> Option<HashMap<String, bool>> {
    let report = Report::parse(text);
    let overrides = report
        .section("disabled services")?
        .iter()
        .filter_map(|line| {
            let (label, state) = line.trim().rsplit_once(" => ")?;
            let disabled = match state {
                "disabled" | "true" => true,
                "enabled" | "false" => false,
                _ => return None,
            };
            Some((label.trim_matches('"').to_owned(), disabled))
        })
        .collect();
    Some(overrides)
}

/// The useful parts of `launchctl print <service>`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inspection {
    pub path: Option<String>,
    pub kind: Option<String>,
    pub state: Option<String>,
    pub program: Option<String>,
    pub arguments: Vec<String>,
    pub pid: Option<String>,
    pub runs: Option<String>,
    pub last_exit: Option<String>,
    pub reason: Option<String>,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
}

pub fn service(text: &str) -> Inspection {
    let report = Report::parse(text);
    let field = |key| report.field(key).map(str::to_owned);
    Inspection {
        path: field("path"),
        kind: field("type"),
        state: field("state"),
        program: field("program"),
        arguments: report
            .section("arguments")
            .unwrap_or_default()
            .iter()
            .map(|line| line.strip_prefix("\t\t").unwrap_or(line).to_owned())
            .collect(),
        pid: field("pid"),
        runs: field("runs"),
        last_exit: field("last terminating signal").or_else(|| field("last exit code")),
        reason: field("immediate reason"),
        stdout: field("stdout path"),
        stderr: field("stderr path"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_column_keeps_unfamiliar_values_out_of_failures() {
        assert_eq!(exit_column("-"), LastExit::Never);
        assert_eq!(exit_column("0"), LastExit::Code(0));
        assert_eq!(exit_column("78"), LastExit::Code(78));
        assert_eq!(exit_column("-15"), LastExit::Signal(15));
        for odd in ["(pe)", "(jt)", "???"] {
            assert_eq!(exit_column(odd), LastExit::Unknown(odd.into()));
            assert!(!exit_column(odd).is_failure());
        }
    }

    #[test]
    fn labels_may_contain_spaces() {
        let parsed = job("\t\t     812      - \tMy Helper Tool").unwrap();
        assert_eq!(parsed.label, "My Helper Tool");
        assert_eq!(parsed.pid, Some(812));
    }

    #[test]
    fn nested_content_cannot_pose_as_a_top_level_field() {
        let report = Report::parse(
            "x = {\n\tpid = 7\n\targuments = {\n\t\tsh\n\tpid = 99\n\t}\n\tstate = running\n}\n",
        );
        assert_eq!(report.field("pid"), Some("7"));
        assert_eq!(report.field("state"), Some("running"));
    }

    #[test]
    fn unrecognised_output_is_reported_not_guessed() {
        assert_eq!(domain_jobs("a completely new format"), None);
        assert_eq!(disabled_overrides(""), None);
        assert_eq!(service("garbage"), Inspection::default());
    }
}
