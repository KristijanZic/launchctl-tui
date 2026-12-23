//! Lending the terminal to another program.

use std::{
    ffi::OsString,
    io::{Write, stdin, stdout},
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use crossterm::{
    execute,
    terminal::{EnterAlternateScreen, enable_raw_mode},
};
use ratatui::DefaultTerminal;
use tokio::{process::Command, task::spawn_blocking};

use super::app::Paged;

/// A program that ends this quickly probably left something to read.
const GLANCE: Duration = Duration::from_millis(500);

/// Show a log in `$PAGER`. The caller must have stopped reading input.
pub async fn page(terminal: &mut DefaultTerminal, paged: Paged) -> Result<()> {
    match paged {
        Paged::File(path) => run(terminal, pager(&path)).await,
        Paged::Text(text) => {
            // Private to this user, and deleted when dropped.
            let mut file = tempfile::Builder::new()
                .prefix("launchctl-tui-")
                .suffix(".log")
                .tempfile()
                .context("creating a temporary file")?;
            file.write_all(text.as_bytes())?;
            run(terminal, pager(file.path())).await
        }
    }
}

fn pager(path: &Path) -> Command {
    let configured = std::env::var("PAGER").unwrap_or_default();
    let mut words = configured.split_whitespace().map(OsString::from);
    let mut command = match words.next() {
        Some(program) => {
            let mut command = Command::new(program);
            command.args(words);
            command
        }
        None => {
            let mut command = Command::new("less");
            // Keep colours, and open at the newest line.
            command.args(["-R", "+G"]);
            command
        }
    };
    command.arg(path);
    command
}

/// Run a command on the normal screen, then take the terminal back.
async fn run(terminal: &mut DefaultTerminal, mut command: Command) -> Result<()> {
    let name = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    ratatui::restore();
    let started = Instant::now();
    let status = command.status().await;
    if let Ok(status) = &status
        && (!status.success() || started.elapsed() < GLANCE)
    {
        print!("\nPress Enter to return to launchctl-tui ");
        let _ = stdout().flush();
        // Any answer will do, including a closed stdin.
        let _ = spawn_blocking(|| stdin().read_line(&mut String::new())).await;
    }
    enable_raw_mode()?;
    execute!(stdout(), EnterAlternateScreen)?;
    terminal.clear()?;
    status.with_context(|| format!("can't run {name}"))?;
    Ok(())
}
