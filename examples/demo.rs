//! The real interface on made-up services: nothing here can read or change
//! launchd. Try it with `cargo run --example demo`.

#[path = "../tests/common/mod.rs"]
mod common;

use anyhow::Result;
use clap::Parser;
use launchctl_tui::{
    cli::Cli,
    tui::{self, Tools},
};

#[tokio::main]
async fn main() -> Result<()> {
    let program = |variable: &str| {
        std::env::var_os(variable).map_or_else(|| "/usr/bin/true".into(), Into::into)
    };
    let tools = Tools {
        log: program("DEMO_LOG"),
        clipboard: program("DEMO_CLIPBOARD"),
        layout: std::env::var_os("DEMO_LAYOUT").map(Into::into),
    };
    tui::run(
        common::launchd(common::Fake::default()),
        tools,
        &Cli::parse(),
    )
    .await
}
