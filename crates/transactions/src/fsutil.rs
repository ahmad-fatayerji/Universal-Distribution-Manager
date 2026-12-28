//! Small filesystem helpers with the error messages this crate wants.

use std::fs::{self, Metadata};
use std::io;
use std::path::Path;
use std::time::Duration;

use udm_core::{Error, ErrorKind, RelPath, Result};

/// Whether an error says that there is nothing at the path.
pub(crate) fn is_absence(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

/// The entry itself, never a link's target. `None` if nothing is there.
pub(crate) fn entry(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(e) if is_absence(&e) => Ok(None),
        Err(e) => Err(Error::io("could not inspect", path)(e)),
    }
}

pub(crate) fn exists(path: &Path) -> Result<bool> {
    Ok(entry(path)?.is_some())
}

/// Replaces the generic "access failed" message with one naming the file when
/// another program holds it.
pub(crate) fn name_in_use(error: Error, path: &RelPath) -> Error {
    if error.kind() == ErrorKind::FileInUse {
        Error::new(ErrorKind::FileInUse, format!("{path} is open in another program"))
    } else {
        error
    }
}

pub(crate) fn source_changed(path: &RelPath) -> Error {
    Error::new(ErrorKind::SourceChanged, format!("{path} changed since the folder was checked"))
}

/// What became of a rename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moved {
    Done,
    /// There is no such file, or no such folder to move it to.
    NothingThere,
    /// Something else is at the destination. It was not touched.
    Occupied,
}

/// Renames without ever replacing anything. Virus scanners and indexers open
/// new files for a moment, so a file in use gets a few more chances.
pub(crate) fn rename(from: &Path, to: &Path, durable: bool) -> Result<Moved> {
    let mut wait = Duration::from_millis(10);
    loop {
        let error = match udm_platform::move_new(from, to, durable) {
            Ok(()) => return Ok(Moved::Done),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Moved::NothingThere),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Ok(Moved::Occupied),
            Err(e) => Error::io("could not move", to)(e),
        };
        let passing = matches!(error.kind(), ErrorKind::FileInUse | ErrorKind::PermissionDenied);
        if !passing || wait > Duration::from_millis(200) {
            return Err(error);
        }
        std::thread::sleep(wait);
        wait *= 2;
    }
}

/// Deletes a folder of our own. Read-only files do not stop it.
pub(crate) fn remove_tree(path: &Path) -> Result<()> {
    if fs::remove_dir_all(path).is_ok() || !exists(path)? {
        return Ok(());
    }
    clear_read_only(path);
    fs::remove_dir_all(path).map_err(Error::io("could not remove", path))
}

fn clear_read_only(dir: &Path) {
    // Failures surface when the folder is removed.
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => clear_read_only(&entry.path()),
            Ok(kind) if kind.is_file() => _ = udm_platform::set_read_only(&entry.path(), false),
            _ => {}
        }
    }
}

/// `name (your copy).ext`, `name (your copy 2).ext`, ... beside `path`.
pub(crate) fn copy_name(path: &RelPath, is_dir: bool, number: u32) -> Result<RelPath> {
    let name = path.file_name();
    let (stem, extension) = match name.rfind('.') {
        Some(at) if at > 0 && !is_dir => name.split_at(at),
        _ => (name, ""),
    };
    let suffix = if number == 1 { " (your copy)".to_owned() } else { format!(" (your copy {number})") };
    // Shorten a long stem rather than produce a name Windows refuses.
    let room = udm_core::limits::MAX_COMPONENT_UTF16.saturating_sub(suffix.len() + extension.encode_utf16().count());
    let mut used = 0;
    let stem: String = stem
        .chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= room
        })
        .collect();
    let file = format!("{stem}{suffix}{extension}");
    let full = match path.parent() {
        Some(parent) => format!("{parent}/{file}"),
        None => file,
    };
    Ok(RelPath::parse(&full)?)
}
