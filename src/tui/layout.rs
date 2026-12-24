//! The sizes of the panes, and the file that keeps them between runs.

use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// Dragging a divider leaves at least this much on both sides.
pub const LEAST_WIDTH: u16 = 30;
pub const LEAST_HEIGHT: u16 = 5;

/// Where the dividers are, for those that have been dragged.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// The list's width beside the other panes.
    pub list_width: Option<Share>,
    /// The details' height above the logs.
    pub details_height: Option<Share>,
}

/// The size of what is before a divider, out of the size of both sides when it
/// was dragged, so that they keep their share of another screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub size: u16,
    pub of: u16,
}

impl Share {
    /// The size out of another total, leaving both sides enough to be of use.
    pub fn out_of(self, all: u16, least: u16) -> u16 {
        let size = u32::from(all) * u32::from(self.size) / u32::from(self.of.max(1));
        let least = least.min(all / 2);
        // The file may hold anything, even more than there is.
        let size = u16::try_from(size).unwrap_or(u16::MAX);
        size.clamp(least, all - least)
    }
}

impl Layout {
    /// The saved layout, or the usual one if there is none that can be read.
    pub fn load(path: &Path) -> Self {
        fs::read(path)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default()
    }

    /// Replace the file in one step, as another instance may be reading it.
    pub fn save(self, path: &Path) -> io::Result<()> {
        let folder = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer_pretty(&mut file, &self)?;
        file.write_all(b"\n")?;
        file.persist(path)?;
        Ok(())
    }
}

/// Where the layout is kept, given `$XDG_STATE_HOME`.
pub fn file(home: &Path, state: Option<OsString>) -> PathBuf {
    state
        .map(PathBuf::from)
        // The specification says to ignore relative paths.
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local/state"))
        .join("launchctl-tui/layout.json")
}
