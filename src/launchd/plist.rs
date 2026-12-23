use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use plist::{Dictionary, Value};

use super::model::{JobKind, Source};

/// A launchd plist on disk, whether or not it could be read.
#[derive(Debug, Clone, PartialEq)]
pub struct PlistFile {
    pub path: PathBuf,
    pub kind: JobKind,
    pub source: Source,
    pub info: Result<PlistInfo, String>,
}

impl PlistFile {
    pub fn load(path: &Path, kind: JobKind, source: Source) -> Self {
        Self {
            path: path.to_owned(),
            kind,
            source,
            info: read(path),
        }
    }

    /// The declared label, or the file name when the plist is unreadable.
    pub fn label(&self) -> String {
        match &self.info {
            Ok(info) => info.label.clone(),
            Err(_) => self
                .path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlistInfo {
    pub label: String,
    pub program: Option<String>,
    pub arguments: Vec<String>,
    pub run_at_load: bool,
    pub keep_alive: KeepAlive,
    /// Human-readable triggers, one per schedule entry.
    pub schedule: Vec<String>,
    pub stdout: Option<String>,
    pub stderr: Option<String>,
    /// `None` when absent or in a conditional form only launchd can evaluate.
    pub disabled: Option<bool>,
    pub session_types: Vec<String>,
    pub binary: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum KeepAlive {
    #[default]
    No,
    Always,
    /// Kept alive only under the named conditions.
    When(Vec<String>),
}

fn read(path: &Path) -> Result<PlistInfo, String> {
    // Opening a FIFO or device would block, so insist on a regular file.
    let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("not a regular file".into());
    }
    parse(&fs::read(path).map_err(|e| e.to_string())?)
}

pub fn parse(bytes: &[u8]) -> Result<PlistInfo, String> {
    let value = Value::from_reader(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let dict = value.as_dictionary().ok_or("not a dictionary")?;
    let mut schedule = Vec::new();
    if let Some(seconds) = dict
        .get("StartInterval")
        .and_then(Value::as_unsigned_integer)
    {
        schedule.push(format!("every {}", duration(seconds)));
    }
    match dict.get("StartCalendarInterval") {
        Some(Value::Dictionary(entry)) => schedule.push(calendar(entry)),
        Some(Value::Array(entries)) => schedule.extend(
            entries
                .iter()
                .filter_map(Value::as_dictionary)
                .map(calendar),
        ),
        _ => {}
    }
    Ok(PlistInfo {
        label: string(dict, "Label").ok_or("no Label key")?,
        program: string(dict, "Program").or_else(|| string(dict, "BundleProgram")),
        arguments: strings(dict, "ProgramArguments"),
        run_at_load: dict
            .get("RunAtLoad")
            .and_then(Value::as_boolean)
            .unwrap_or(false),
        keep_alive: match dict.get("KeepAlive") {
            Some(Value::Boolean(true)) => KeepAlive::Always,
            Some(Value::Dictionary(conditions)) => {
                KeepAlive::When(conditions.keys().cloned().collect())
            }
            _ => KeepAlive::No,
        },
        schedule,
        stdout: string(dict, "StandardOutPath"),
        stderr: string(dict, "StandardErrorPath"),
        disabled: dict.get("Disabled").and_then(Value::as_boolean),
        session_types: strings(dict, "LimitLoadToSessionType"),
        binary: bytes.starts_with(b"bplist"),
    })
}

/// The most plist text worth showing. Real ones are a few kilobytes.
const MAX_TEXT: u64 = 1024 * 1024;

/// A plist as readable text: XML as written, binary converted to XML. An
/// unparseable file is still returned as it is, so the user can see why.
pub fn read_text(path: &Path) -> Result<String, String> {
    let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err("not a regular file".into());
    }
    if metadata.len() > MAX_TEXT {
        return Err("too large to show".into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"bplist") {
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    let value = Value::from_reader(Cursor::new(&bytes)).map_err(|e| e.to_string())?;
    let mut xml = Vec::new();
    value.to_writer_xml(&mut xml).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&xml).into_owned())
}

fn string(dict: &Dictionary, key: &str) -> Option<String> {
    dict.get(key)?.as_string().map(str::to_owned)
}

/// A key that may hold one string or a list of them.
fn strings(dict: &Dictionary, key: &str) -> Vec<String> {
    match dict.get(key) {
        Some(Value::String(one)) => vec![one.clone()],
        Some(Value::Array(many)) => many
            .iter()
            .filter_map(Value::as_string)
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn duration(seconds: u64) -> String {
    match seconds {
        s if s >= 86_400 && s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s >= 3_600 && s % 3_600 == 0 => format!("{}h", s / 3_600),
        s if s >= 60 && s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// Describe one `StartCalendarInterval` entry. Missing keys are wildcards.
fn calendar(entry: &Dictionary) -> String {
    let get = |key| entry.get(key).and_then(Value::as_unsigned_integer);
    let part = |value: Option<u64>| value.map_or("*".to_owned(), |v| format!("{v:02}"));
    let mut text = String::new();
    if let Some(day) = get("Weekday") {
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        // launchd accepts both 0 and 7 for Sunday.
        text += DAYS[(day % 7) as usize];
        text.push(' ');
    }
    if get("Month").is_some() || get("Day").is_some() {
        text += &format!("month {} day {} ", part(get("Month")), part(get("Day")));
    }
    text + &format!("at {}:{}", part(get("Hour")), part(get("Minute")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xml(body: &str) -> Result<PlistInfo, String> {
        parse(format!("<plist version=\"1.0\"><dict>{body}</dict></plist>").as_bytes())
    }

    #[test]
    fn schedules_are_readable() {
        let info = xml("<key>Label</key><string>a</string>\
             <key>StartInterval</key><integer>3600</integer>\
             <key>StartCalendarInterval</key><array>\
             <dict><key>Weekday</key><integer>7</integer><key>Hour</key><integer>3</integer>\
             <key>Minute</key><integer>5</integer></dict>\
             <dict><key>Day</key><integer>1</integer></dict></array>")
        .unwrap();
        assert_eq!(
            info.schedule,
            ["every 1h", "Sun at 03:05", "month * day 01 at *:*"]
        );
    }

    #[test]
    fn conditional_values_are_tolerated() {
        let info = xml("<key>Label</key><string>a</string>\
             <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\
             <key>Disabled</key><dict><key>x</key><true/></dict>\
             <key>LimitLoadToSessionType</key><string>Background</string>")
        .unwrap();
        assert_eq!(
            info.keep_alive,
            KeepAlive::When(vec!["SuccessfulExit".into()])
        );
        assert_eq!(info.disabled, None);
        assert_eq!(info.session_types, ["Background"]);
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(parse(b"nonsense").is_err());
        assert_eq!(xml("").unwrap_err(), "no Label key");
    }
}
