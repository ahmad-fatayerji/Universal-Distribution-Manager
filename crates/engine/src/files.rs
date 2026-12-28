//! The small files that hold what is not in the database, each with one owner
//! who says what a missing or damaged one means.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;
use udm_core::{Error, Result};

/// Replaces the file as a whole, and creates the folder it is in: a crash leaves
/// the old content or the new one. Two callers must not write the same file at
/// once.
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
    udm_platform::replace_file(&temporary, path)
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
