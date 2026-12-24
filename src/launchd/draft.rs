//! Editing a plist through a private copy, so the real file only ever changes
//! from one valid version to another.

use std::{
    ffi::OsString,
    fs::{self, Permissions},
    io::{Cursor, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

use plist::Value;
use rustix::fs::{Access, access};
use tempfile::TempDir;

use super::{launchctl::Invocation, model::ServiceId, plist::parse};

#[derive(Debug)]
pub struct Draft {
    pub id: ServiceId,
    path: PathBuf,
    /// The file as it was when editing started.
    original: Vec<u8>,
    /// What the editor was given: the same content, always as XML.
    text: Vec<u8>,
    mode: u32,
    owner: u32,
    group: u32,
    /// Holds the working copy, readable only by this user.
    directory: TempDir,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Review {
    Unchanged,
    Invalid(String),
    Valid,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    /// The file changed after editing started.
    Conflict,
    Failed(String),
}

impl Draft {
    pub fn open(id: ServiceId, path: &Path) -> Result<Self, String> {
        // Follow links, so that saving updates the file and keeps the link.
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if path.starts_with("/nix/store") {
            return Err("it lives in the Nix store, which can't be changed".into());
        }
        let metadata = fs::metadata(&path).map_err(|e| e.to_string())?;
        if !metadata.is_file() {
            return Err("it isn't a regular file".into());
        }
        let original = fs::read(&path).map_err(|e| e.to_string())?;
        let text = if original.starts_with(b"bplist") {
            to_xml(&original)?
        } else {
            original.clone()
        };
        let directory = tempfile::Builder::new()
            .prefix("launchctl-tui-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let draft = Self {
            id,
            path,
            original,
            text,
            mode: metadata.mode() & 0o7777,
            owner: metadata.uid(),
            group: metadata.gid(),
            directory,
        };
        fs::write(draft.working_copy(), &draft.text).map_err(|e| e.to_string())?;
        Ok(draft)
    }

    /// The file being edited.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The copy to open in an editor. Same name, so editors recognise it.
    pub fn working_copy(&self) -> PathBuf {
        self.directory
            .path()
            .join(self.path.file_name().unwrap_or("service.plist".as_ref()))
    }

    /// Whether something generates this file and would undo an edit.
    pub fn is_generated(&self) -> bool {
        let nix = b"/nix/store/";
        self.mode & 0o200 == 0 && self.original.windows(nix.len()).any(|part| part == nix)
    }

    /// Whether replacing the file needs root.
    pub fn needs_root(&self) -> bool {
        self.path
            .parent()
            .is_none_or(|directory| access(directory, Access::WRITE_OK).is_err())
    }

    /// Check what the editor left behind. Blocking.
    pub fn review(&self) -> Review {
        let copy = self.working_copy();
        let edited = match fs::read(&copy) {
            Ok(edited) => edited,
            Err(e) => return Review::Invalid(e.to_string()),
        };
        if edited == self.text {
            return Review::Unchanged;
        }
        let lint = Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&copy)
            .output();
        match lint {
            Err(e) => return Review::Invalid(format!("plutil: {e}")),
            Ok(lint) if !lint.status.success() => {
                let output = [lint.stdout, lint.stderr].concat();
                let output = String::from_utf8_lossy(&output);
                // Leave out the working copy's path, which means nothing here.
                let prefix = format!("{}: ", copy.display());
                return Review::Invalid(output.trim().replace(&prefix, ""));
            }
            Ok(_) => {}
        }
        // Well-formed isn't enough: launchd also needs a label.
        match parse(&edited) {
            Ok(_) => Review::Valid,
            Err(e) => Review::Invalid(e),
        }
    }

    /// Prepare to replace the file, refusing if it changed since it was
    /// opened. Returns the commands to run as root, or none if it is done.
    pub fn save(&self, overwrite: bool) -> Result<Vec<Invocation>, SaveError> {
        let failed = |e: std::io::Error| SaveError::Failed(e.to_string());
        if !overwrite && fs::read(&self.path).map_err(failed)? != self.original {
            return Err(SaveError::Conflict);
        }
        let mut contents = fs::read(self.working_copy()).map_err(failed)?;
        if self.original.starts_with(b"bplist") {
            contents = to_binary(&contents).map_err(SaveError::Failed)?;
        }
        if self.needs_root() {
            return self.root_commands(&contents);
        }
        // Rename into place, so launchd never sees a half-written file.
        let directory = self.path.parent().unwrap_or(Path::new("/"));
        let mut file = tempfile::Builder::new()
            .prefix(".launchctl-tui-")
            .tempfile_in(directory)
            .map_err(failed)?;
        file.write_all(&contents).map_err(failed)?;
        file.as_file()
            .set_permissions(Permissions::from_mode(self.mode))
            .map_err(failed)?;
        file.as_file().sync_all().map_err(failed)?;
        file.persist(&self.path).map_err(|e| failed(e.error))?;
        Ok(Vec::new())
    }

    fn root_commands(&self, contents: &[u8]) -> Result<Vec<Invocation>, SaveError> {
        let failed = |e: std::io::Error| SaveError::Failed(e.to_string());
        let staged = self.directory.path().join("staged");
        fs::write(&staged, contents).map_err(failed)?;
        // Not ending in .plist, so launchd ignores it if we stop half-way.
        let mut beside = OsString::from(&self.path);
        beside.push(".launchctl-tui");
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or(SaveError::Failed("its path isn't valid UTF-8".into()))
        };
        let beside = text(Path::new(&beside))?;
        Ok(vec![
            Invocation {
                program: "/usr/bin/install",
                args: vec![
                    "-m".into(),
                    format!("{:o}", self.mode),
                    "-o".into(),
                    self.owner.to_string(),
                    "-g".into(),
                    self.group.to_string(),
                    text(&staged)?,
                    beside.clone(),
                ],
                root: true,
            },
            Invocation {
                program: "/bin/mv",
                args: vec!["-f".into(), beside, text(&self.path)?],
                root: true,
            },
        ])
    }
}

fn to_xml(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut xml = Vec::new();
    read(bytes)?
        .to_writer_xml(&mut xml)
        .map_err(|e| e.to_string())?;
    Ok(xml)
}

fn to_binary(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut binary = Vec::new();
    read(bytes)?
        .to_writer_binary(&mut binary)
        .map_err(|e| e.to_string())?;
    Ok(binary)
}

fn read(bytes: &[u8]) -> Result<Value, String> {
    Value::from_reader(Cursor::new(bytes)).map_err(|e| e.to_string())
}
