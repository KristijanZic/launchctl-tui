use std::io::{IsTerminal, stdout};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use launchctl_tui::{
    cli::Cli,
    launchd::{backend::Launchd, discovery::standard_roots, launchctl::Launchctl},
    tui::{self, Tools, layout},
};

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let uid = rustix::process::geteuid();
    ensure!(
        !uid.is_root(),
        "run launchctl-tui as yourself, not as root: your own agents aren't visible to root"
    );
    ensure!(stdout().is_terminal(), "launchctl-tui needs a terminal");
    let home = std::env::home_dir().context("can't find your home directory")?;
    let launchd = Launchd::new(Launchctl, cli.domains(uid.as_raw()), standard_roots(&home));
    let tools = Tools {
        layout: Some(layout::file(&home, std::env::var_os("XDG_STATE_HOME"))),
        ..Tools::default()
    };
    tui::run(launchd, tools, &cli).await
}
