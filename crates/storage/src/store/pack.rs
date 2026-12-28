//! Pack files: a short header followed by stored chunks, only ever appended to.
//! What is where is known to the database alone, so bytes that no row points at
//! are simply dead space.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

use udm_core::{Error, Result};

pub(crate) const MAGIC: &[u8; 8] = b"UDMPACK1";
pub(crate) const HEADER: u64 = MAGIC.len() as u64;
/// Size of a full pack: large enough that there are few files, small enough
/// that reclaiming space never has to rewrite much at once.
pub(crate) const TARGET: u64 = 256 << 20;
const EXTENSION: &str = "udmpack";

pub(crate) fn path(folder: &Path, pack: u32) -> PathBuf {
    folder.join(format!("{pack:08}.{EXTENSION}"))
}

/// Every pack file in the folder with its length.
pub(crate) fn list(folder: &Path) -> Result<Vec<(u32, u64)>> {
    let fail = || Error::io("could not list the history folder", folder);
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).map_err(fail())? {
        let entry = entry.map_err(fail())?;
        let name = entry.path();
        let number = name.file_stem().and_then(|s| s.to_str()).and_then(|s| s.parse().ok());
        // Only what is spelled exactly the way we do it.
        if let Some(number) = number.filter(|number| path(folder, *number) == name) {
            found.push((number, entry.metadata().map_err(fail())?.len()));
        }
    }
    found.sort_unstable();
    Ok(found)
}

pub(crate) fn create(folder: &Path, pack: u32) -> Result<File> {
    let path = path(folder, pack);
    let fail = || Error::io("could not create", &path);
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(&path).map_err(fail())?;
    if let Err(error) = write_at(&file, MAGIC, 0) {
        drop(file);
        // Otherwise cleaning up finds it.
        let _ = fs::remove_file(&path);
        return Err(fail()(error));
    }
    Ok(file)
}

pub(crate) fn open_for_append(folder: &Path, pack: u32) -> Result<File> {
    let path = path(folder, pack);
    OpenOptions::new().read(true).write(true).open(&path).map_err(Error::io("could not open", &path))
}

/// Positional, so that threads can write different places of one file at once.
pub(crate) fn write_at(file: &File, mut bytes: &[u8], mut offset: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_write(bytes, offset) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => {
                bytes = &bytes[written..];
                offset += written as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Fails with `UnexpectedEof` if the file ends first.
pub(crate) fn read_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !buffer.is_empty() {
        match file.seek_read(buffer, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => {
                buffer = &mut std::mem::take(&mut buffer)[read..];
                offset += read as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
