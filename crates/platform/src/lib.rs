//! Filesystem behaviour that depends on the operating system, behind a small
//! portable interface. Only Windows is implemented; a port adds a sibling of
//! `windows.rs` with the same functions.

use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use udm_core::{Error, ErrorKind, RelPath, Result};

#[cfg(windows)]
#[path = "windows.rs"]
mod sys;
#[cfg(not(windows))]
compile_error!("udm-platform is only implemented for Windows");

pub use sys::{free_space, is_link, processes_using, replace_file, same_volume, set_read_only, volume_size};

/// A folder that files may be read from and written to, and nothing outside it.
///
/// [`RelPath`] already rules out lexical escapes. This type rules out the other
/// kind: links and junctions *inside* the folder that lead out of it. Checks are
/// made on open handles where possible, so swapping a folder for a junction
/// between check and use does not help an attacker read foreign files.
#[derive(Debug, Clone)]
pub struct SafeRoot {
    path: PathBuf,
    /// With every link in the root's own path resolved. The user picked the
    /// root, so links leading *to* it are fine.
    real: PathBuf,
}

impl SafeRoot {
    pub fn open(path: &Path) -> Result<Self> {
        let real = sys::real_path_of_dir(path).map_err(Error::io("could not open folder", path))?;
        Ok(Self { path: path.to_owned(), real })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn native(&self, path: &RelPath) -> PathBuf {
        path.to_native(&self.path)
    }

    /// Opens an existing regular file for reading. Refuses links, folders and
    /// anything reached through a link. Other programs may keep it open.
    pub fn open_file(&self, path: &RelPath) -> Result<File> {
        let native = self.native(path);
        let file = sys::open_no_follow(&native).map_err(Error::io("could not open", &native))?;
        let metadata = file.metadata().map_err(Error::io("could not inspect", &native))?;
        if is_link(&metadata) || !metadata.is_file() {
            return Err(not_regular(path));
        }
        let real = sys::real_path(&file).map_err(Error::io("could not inspect", &native))?;
        if !is_beneath(&self.real, &real) {
            return Err(escapes(path));
        }
        Ok(file)
    }

    /// Metadata of the entry itself, never of a link's target. `None` if there
    /// is nothing at that path.
    pub fn metadata(&self, path: &RelPath) -> Result<Option<Metadata>> {
        let native = self.native(path);
        match fs::symlink_metadata(&native) {
            Ok(metadata) => {
                self.check_parent(path)?;
                Ok(Some(metadata))
            }
            // A parent that is a file rather than a folder also means "nothing here".
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
            Err(e) => Err(Error::io("could not inspect", &native)(e)),
        }
    }

    /// Creates the folder that will contain `path`, and verifies that it really
    /// lies in this root. Call before writing, renaming or deleting `path`.
    pub fn prepare_parent(&self, path: &RelPath) -> Result<()> {
        if let Some(parent) = path.parent() {
            self.create_dir(&parent)?;
        }
        Ok(())
    }

    /// Creates a folder and its parents, never through a link.
    pub fn create_dir(&self, dir: &RelPath) -> Result<()> {
        for step in dir.ancestors().chain([dir.clone()]) {
            let native = self.native(&step);
            match fs::create_dir(&native) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let metadata = fs::symlink_metadata(&native).map_err(Error::io("could not inspect", &native))?;
                    if is_link(&metadata) || !metadata.is_dir() {
                        return Err(Error::new(ErrorKind::Conflict, format!("{step} is in the way of a folder")));
                    }
                }
                Err(e) => return Err(Error::io("could not create folder", &native)(e)),
            }
        }
        Ok(())
    }

    /// Verifies that the existing parent folder of `path` lies in this root.
    pub fn check_parent(&self, path: &RelPath) -> Result<()> {
        let Some(parent) = path.parent() else { return Ok(()) };
        let native = self.native(&parent);
        let real = sys::real_path_of_dir(&native).map_err(Error::io("could not open folder", &native))?;
        if is_beneath(&self.real, &real) { Ok(()) } else { Err(escapes(path)) }
    }
}

fn is_beneath(root: &Path, path: &Path) -> bool {
    let mut inner = path.components();
    root.components().all(|expected| {
        inner
            .next()
            .is_some_and(|found| found.as_os_str().to_ascii_lowercase() == expected.as_os_str().to_ascii_lowercase())
    })
}

fn escapes(path: &RelPath) -> Error {
    Error::new(ErrorKind::UnsafePath, format!("{path} leads outside the selected folder"))
}

fn not_regular(path: &RelPath) -> Error {
    Error::new(ErrorKind::UnsafePath, format!("{path} is a link or special file"))
}

/// Flushes file content to the device.
pub fn sync(file: &File, path: &Path) -> Result<()> {
    file.sync_all().map_err(Error::io("could not save", path))
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::process::Command;

    use super::*;

    fn path(text: &str) -> RelPath {
        RelPath::parse(text).unwrap()
    }

    /// Junctions need no special privilege, unlike symbolic links.
    fn junction(link: &Path, target: &Path) {
        let status = Command::new("cmd").args(["/C", "mklink", "/J"]).arg(link).arg(target).output().unwrap();
        assert!(status.status.success(), "{status:?}");
    }

    #[test]
    fn reads_inside_and_refuses_junctions_out() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "secret").unwrap();
        let inside = tempfile::tempdir().unwrap();
        fs::create_dir(inside.path().join("real")).unwrap();
        fs::write(inside.path().join("real/ok.txt"), "ok").unwrap();
        junction(&inside.path().join("escape"), outside.path());

        let root = SafeRoot::open(inside.path()).unwrap();
        let mut text = String::new();
        root.open_file(&path("real/ok.txt")).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "ok");

        let kind = |r: Result<File>| r.unwrap_err().kind();
        assert_eq!(kind(root.open_file(&path("escape/secret.txt"))), ErrorKind::UnsafePath);
        assert_eq!(root.metadata(&path("escape/secret.txt")).unwrap_err().kind(), ErrorKind::UnsafePath);
        assert!(root.prepare_parent(&path("escape/new.txt")).is_err());
        assert!(root.create_dir(&path("escape/sub/dir")).is_err());
        assert!(!outside.path().join("sub").exists());
        assert_eq!(kind(root.open_file(&path("missing.txt"))), ErrorKind::NotFound);
        assert!(root.metadata(&path("missing/x")).unwrap().is_none());
    }

    #[test]
    fn a_root_reached_through_a_junction_works() {
        let real = tempfile::tempdir().unwrap();
        fs::write(real.path().join("a.txt"), "a").unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let link = elsewhere.path().join("library");
        junction(&link, real.path());
        assert!(SafeRoot::open(&link).unwrap().open_file(&path("a.txt")).is_ok());
    }

    #[test]
    fn replaces_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("new"), dir.path().join("old"));
        fs::write(&from, "new").unwrap();
        fs::write(&to, "old").unwrap();
        replace_file(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(&to).unwrap(), "new");
        assert!(!from.exists());
    }

    #[test]
    fn reports_space_and_volumes() {
        let dir = tempfile::tempdir().unwrap();
        let free = free_space(dir.path()).unwrap();
        assert!(free > 0 && free <= volume_size(dir.path()).unwrap());
        assert!(free_space(&dir.path().join("not/created/yet")).is_ok());
        assert!(same_volume(dir.path(), &dir.path().join("not/created/yet")).unwrap());
    }

    #[test]
    fn names_the_program_that_holds_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let held = dir.path().join("held.txt");
        fs::write(&held, "x").unwrap();
        assert!(processes_using(std::slice::from_ref(&held)).unwrap().is_empty());
        let _open = File::open(&held).unwrap();
        assert_eq!(processes_using(&[held]).unwrap().len(), 1, "this test process holds the file");
    }
}
