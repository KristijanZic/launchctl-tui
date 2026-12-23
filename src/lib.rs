//! A terminal UI for macOS launchd services.

#[cfg(not(target_os = "macos"))]
compile_error!("launchctl-tui only supports macOS");

pub mod cli;
pub mod launchd;
pub mod tui;
