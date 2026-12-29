//! The small files that hold what is not in the database, each with one owner
//! who says what a missing or damaged one means.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use udm_core::{Error, ErrorKind, Result};

/// Windows does not replace a file while somebody has it open: another thread
/// that reads it, or a virus scanner. Both are done in a moment.
const PATIENCE: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(10);

/// Replaces the file as a whole, and creates the folder it is in: a crash leaves
/// the old content or the new one. It can be read at the same time, but two
/// callers must not write the same file at once.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(Error::io("could not create folder", folder))?;
    }
    let temporary = path.with_extension("tmp");
    let written = File::create(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    written.map_err(Error::io("could not write", &temporary))?;
    let until = Instant::now() + PATIENCE;
    loop {
        match udm_platform::replace_file(&temporary, path) {
            Err(error)
                if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::FileInUse)
                    && Instant::now() < until =>
            {
                thread::sleep(PAUSE);
            }
            done => return done,
        }
    }
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    replace(path, &serde_json::to_vec(value).map_err(|error| Error::internal(error.to_string()))?)
}

/// `None` for a file that is missing, damaged or longer than `limit`.
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path, limit: u64) -> Option<T> {
    let mut text = String::new();
    File::open(path).ok()?.take(limit).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As when the window shows what another thread is about to write anew.
    #[test]
    fn a_file_that_is_being_read_is_replaced_a_moment_later() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("list.json");
        write_json(&path, &vec![1]).unwrap();
        let reader = File::open(&path).unwrap();
        thread::scope(|scope| {
            let writer = scope.spawn(|| write_json(&path, &vec![2]));
            while !path.with_extension("tmp").exists() && !writer.is_finished() {
                thread::yield_now();
            }
            // Long enough for it to try.
            thread::sleep(Duration::from_millis(100));
            drop(reader);
            writer.join().unwrap().unwrap();
        });
        assert_eq!(read_json(&path, 100), Some(vec![2]));
    }

    #[test]
    fn a_file_is_replaced_as_a_whole_and_read_within_its_limit() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("folder/list.json");
        assert_eq!(read_json::<Vec<u32>>(&path, 100), None);
        write_json(&path, &vec![1, 2, 3]).unwrap();
        write_json(&path, &vec![4]).unwrap();
        assert_eq!(read_json(&path, 100), Some(vec![4]));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "nothing is left beside it");
        assert_eq!(read_json::<Vec<u32>>(&path, 2), None, "longer than anything this app writes");
        fs::write(&path, "[1, 2").unwrap();
        assert_eq!(read_json::<Vec<u32>>(&path, 100), None);
    }
}
