//! Lending the terminal to another program.
//!
//! The caller must have stopped reading input. An error from these functions
//! means the terminal itself couldn't be taken back.

use std::{
    ffi::OsString,
    io::{Write, stdin, stdout},
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use anyhow::Result;
use crossterm::{
    event::{DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture},
    execute,
    style::Print,
    terminal::{EnterAlternateScreen, enable_raw_mode},
};
use ratatui::DefaultTerminal;
use tokio::{process::Command, task::spawn_blocking};

use crate::launchd::{
    actions::Job,
    backend::{JobError, Launchd},
    draft::Draft,
    launchctl::Runner,
};

use super::app::{Divider, EditRequest, Msg, Paged};

/// A pager that ends this quickly probably left something to read.
const GLANCE: Duration = Duration::from_millis(500);

/// Take over the terminal, making sure a panic gives it back.
pub fn start() -> Result<DefaultTerminal> {
    // Also installs a panic hook that restores the screen.
    let terminal = ratatui::try_init()?;
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        stop_reports();
        hook(info);
    }));
    execute!(stdout(), EnableMouseCapture, EnableFocusChange)?;
    Ok(terminal)
}

/// Give the mouse cursor the shape for dragging this, or the usual one again.
/// Terminals that can't do this ignore it.
pub fn show_resizing(divider: Option<Divider>) {
    static SHOWN: Mutex<Option<Divider>> = Mutex::new(None);
    let mut shown = SHOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if *shown != divider {
        *shown = divider;
        let shape = match divider {
            Some(Divider::List) => "ew-resize",
            Some(Divider::Details) => "ns-resize",
            None => "default",
        };
        let _ = execute!(stdout(), Print(format_args!("\x1b]22;{shape}\x1b\\")));
    }
}

fn stop_reports() {
    // First, as some terminals pick a cursor when they stop reporting the mouse.
    show_resizing(None);
    // Nothing useful can be done if the terminal is gone.
    let _ = execute!(stdout(), DisableFocusChange, DisableMouseCapture);
}

pub fn give_back() {
    stop_reports();
    ratatui::restore();
}

/// Show a log in `$PAGER`.
pub async fn page(terminal: &mut DefaultTerminal, paged: Paged) -> Result<Option<Msg>> {
    // Deleted when dropped, so it has to outlive the pager.
    let mut copy = None;
    let path = match paged {
        Paged::File(path) => path,
        Paged::Text(text) => match write_private(&text) {
            Ok(file) => copy.insert(file).path().to_owned(),
            Err(e) => return Ok(Some(Msg::Failure(format!("Can't open the pager: {e}")))),
        },
    };
    let mut command = configured(&["PAGER"]).unwrap_or_else(|| {
        let mut less = Command::new("less");
        // Keep colours, and open at the newest line.
        less.args(["-R", "+G"]);
        less
    });
    command.arg(path);

    give_back();
    let started = Instant::now();
    let result = run(&mut command).await;
    if result == Ok(true) && started.elapsed() < GLANCE || result == Ok(false) {
        pause().await;
    }
    take_back(terminal)?;
    Ok(result.err().map(Msg::Failure))
}

fn write_private(text: &str) -> std::io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new()
        .prefix("launchctl-tui-")
        .suffix(".log")
        .tempfile()?;
    file.write_all(text.as_bytes())?;
    Ok(file)
}

/// Edit a plist in `$VISUAL` or `$EDITOR`, then check the result.
pub async fn edit(terminal: &mut DefaultTerminal, request: EditRequest) -> Result<Msg> {
    let draft = match request {
        EditRequest::Again(draft) => draft,
        EditRequest::Open(id, path) => match Draft::open(id, &path) {
            Ok(draft) => Arc::new(draft),
            Err(e) => return Ok(Msg::Failure(format!("Can't edit {}: {e}", path.display()))),
        },
    };
    let mut command = configured(&["VISUAL", "EDITOR"]).unwrap_or_else(|| Command::new("vi"));
    command.arg(draft.working_copy());

    give_back();
    let result = run(&mut command).await;
    take_back(terminal)?;
    let review = match result {
        Err(e) => Err(e),
        // Editors do this on purpose, as vim does for :cq.
        Ok(false) => Err("The editor reported an error, so nothing was saved".into()),
        Ok(true) => {
            let draft = draft.clone();
            spawn_blocking(move || draft.review())
                .await
                .map_err(|e| e.to_string())
        }
    };
    Ok(Msg::Edited(draft, review))
}

/// Let `sudo` ask for a password, then finish the job while it still may.
pub async fn authorize<R: Runner>(
    terminal: &mut DefaultTerminal,
    launchd: &Launchd<R>,
    mut job: Job,
) -> Result<Msg> {
    give_back();
    println!("\n{} needs administrator rights:\n", job.title);
    for step in &job.steps[job.done..] {
        println!("  {step}");
    }
    println!();
    let authorized = run(Command::new("/usr/bin/sudo").arg("-v")).await;
    let result = match authorized {
        Ok(true) => launchd.perform(&mut job, true).await,
        Ok(false) => Err(JobError::Failed("sudo was cancelled or refused".into())),
        Err(e) => Err(JobError::Failed(e)),
    };
    take_back(terminal)?;
    Ok(Msg::JobDone(job, result))
}

/// The command in the first of these variables that is set, with any
/// arguments it includes.
fn configured(variables: &[&str]) -> Option<Command> {
    let value = variables
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty())?;
    let mut words = value.split_whitespace().map(OsString::from);
    let mut command = Command::new(words.next()?);
    command.args(words);
    Some(command)
}

/// Run a command on the normal screen. Returns whether it succeeded.
async fn run(command: &mut Command) -> Result<bool, String> {
    let status = command.status().await;
    let program = Path::new(command.as_std().get_program());
    status
        .map(|status| status.success())
        .map_err(|e| format!("Can't run {}: {e}", program.display()))
}

async fn pause() {
    print!("\nPress Enter to return to launchctl-tui ");
    let _ = stdout().flush();
    // Any answer will do, including a closed stdin.
    let _ = spawn_blocking(|| stdin().read_line(&mut String::new())).await;
}

fn take_back(terminal: &mut DefaultTerminal) -> Result<()> {
    enable_raw_mode()?;
    execute!(
        stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableFocusChange
    )?;
    terminal.clear()?;
    Ok(())
}
