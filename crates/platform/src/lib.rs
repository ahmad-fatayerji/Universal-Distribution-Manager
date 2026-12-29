//! Filesystem behaviour that depends on the operating system, behind a small
//! portable interface. Only Windows is implemented; a port adds a sibling of
//! `windows.rs` with the same functions.

use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Path, PathBuf};

use udm_core::{Error, ErrorKind, FileTree, RelPath, Result, TreeFile};

#[cfg(windows)]
mod com;
#[cfg(windows)]
mod direct;
#[cfg(windows)]
#[path = "windows.rs"]
mod sys;
#[cfg(not(windows))]
compile_error!("udm-platform is only implemented for Windows");

mod interrupt;
pub use com::keep_com;
pub use interrupt::{catch_interrupts, interrupted};
pub use sys::{
    FileStamp, file_stamp, free_space, in_background, is_link, keeps_order, local_offset_seconds, lower_priority,
    move_new, processes_using, replace_file, same_volume, seek_penalty, set_read_only, volume_size, write_out,
};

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
    /// `None` where the shortcuts do not apply, as on network shares.
    direct: Option<direct::Direct>,
}

impl SafeRoot {
    pub fn open(path: &Path) -> Result<Self> {
        let real = sys::real_path_of_dir(path).map_err(Error::io("could not open folder", path))?;
        let direct = sys::volume_serial(&real).ok().and_then(|volume| direct::Direct::new(&real, volume));
        Ok(Self { path: path.to_owned(), real, direct })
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

    /// [`Self::open_file`] for reading a file from start to end, together with
    /// its stamp at this moment.
    pub fn open_to_scan(&self, path: &RelPath) -> Result<(File, FileStamp)> {
        if let Some(opened) = self.direct.as_ref().and_then(|direct| direct.open(path)) {
            return Ok(opened);
        }
        let file = self.open_file(path)?;
        let stamp = file_stamp(&file).map_err(Error::io("could not inspect", self.native(path)))?;
        Ok((file, stamp))
    }

    /// The current stamp of an existing regular file, usually without opening
    /// it, which is about ten times as fast. As exact as [`file_stamp`]: unlike
    /// a folder listing it includes what a program that still has the file open
    /// has written. Refuses what [`Self::open_file`] refuses.
    pub fn stamp(&self, path: &RelPath) -> Result<FileStamp> {
        match self.direct.as_ref().and_then(|direct| direct.stamp(path)) {
            Some(stamp) => Ok(stamp),
            None => self.open_to_scan(path).map(|(_, stamp)| stamp),
        }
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

impl FileTree for SafeRoot {
    fn open(&self, path: &RelPath) -> Result<Box<dyn TreeFile>> {
        Ok(Box::new(self.open_file(path)?))
    }

    fn folder(&self) -> Option<&Path> {
        Some(&self.path)
    }
}

fn is_beneath(root: &Path, path: &Path) -> bool {
    let mut inner = path.components();
    root.components()
        .all(|expected| inner.next().is_some_and(|found| found.as_os_str().eq_ignore_ascii_case(expected.as_os_str())))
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
    use std::os::windows::fs::OpenOptionsExt;
    use std::process::Command;

    use super::*;

    fn path(text: &str) -> RelPath {
        RelPath::parse(text).unwrap()
    }

    #[test]
    fn local_time_is_what_windows_says() {
        // Summer and winter, now and under older rules, and before 1970.
        let moments = [1_798_416_000i64, 1_782_604_800, 1_120_000_000, 1_136_000_000, -86_400];
        let script = moments.map(|unix| {
            format!("[TimeZoneInfo]::Local.GetUtcOffset([DateTimeOffset]::FromUnixTimeSeconds({unix})).TotalSeconds")
        });
        let output = Command::new("powershell").args(["-NoProfile", "-Command", &script.join(";")]).output().unwrap();
        let expected: Vec<i32> =
            String::from_utf8(output.stdout).unwrap().lines().map(|line| line.trim().parse().unwrap()).collect();
        assert_eq!(moments.map(local_offset_seconds).to_vec(), expected);
        assert_eq!([i64::MIN, i64::MAX].map(local_offset_seconds), [0, 0]);
    }

    #[test]
    fn work_in_the_background_ends_with_what_it_was_for() {
        use windows::Win32::System::Threading::*;
        // It cannot be begun twice, which is the only way to ask.
        let is_background = || unsafe {
            let begun = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN).is_ok();
            if begun {
                SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END).unwrap();
            }
            !begun
        };
        std::thread::spawn(move || {
            lower_priority();
            assert!(!is_background());
            let nested = in_background(|| [is_background(), in_background(is_background), is_background()]);
            assert_eq!((nested, is_background()), ([true; 3], false));
            assert!(std::panic::catch_unwind(|| in_background(|| panic!("on purpose"))).is_err());
            assert!(!is_background());
            assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, THREAD_PRIORITY_BELOW_NORMAL.0);
        })
        .join()
        .unwrap();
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
    fn stamps_by_name_equal_stamps_of_open_files() {
        use std::io::Write;
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.txt"), "secret").unwrap();
        let inside = tempfile::tempdir().unwrap();
        let at = |name: &str| inside.path().join(name);
        fs::create_dir(at("sub")).unwrap();
        fs::write(at("sub/\u{e9}t\u{e9}.txt"), "summer").unwrap();
        junction(&at("escape"), outside.path());
        let deep = vec!["d".repeat(100); 4].join("/");
        fs::create_dir_all(fs::canonicalize(inside.path()).unwrap().join(deep.replace('/', "\\"))).unwrap();
        fs::write(fs::canonicalize(inside.path()).unwrap().join(format!("{deep}/f").replace('/', "\\")), "f").unwrap();

        let root = SafeRoot::open(inside.path()).unwrap();
        let ordinary = SafeRoot { direct: None, ..root.clone() };
        assert!(root.direct.is_some(), "temporary folders are on a local drive");
        let mut writer = File::options().append(true).open(at("sub/\u{e9}t\u{e9}.txt")).unwrap();
        for name in ["sub/\u{e9}t\u{e9}.txt", "SUB/\u{c9}T\u{c9}.TXT", &format!("{deep}/f")] {
            // A program that keeps the file open while it writes.
            writer.write_all(b"more").unwrap();
            let path = path(name);
            let expected = file_stamp(&root.open_file(&path).unwrap()).unwrap();
            assert_eq!(root.direct.as_ref().unwrap().stamp(&path), Some(expected), "{name}");
            for root in [&root, &ordinary] {
                assert_eq!(root.stamp(&path).unwrap(), expected);
                let (mut file, stamp) = root.open_to_scan(&path).unwrap();
                assert_eq!((stamp, file_stamp(&file).unwrap()), (expected, expected));
                let mut content = Vec::new();
                file.read_to_end(&mut content).unwrap();
                assert_eq!(content.len() as u64, expected.size);
            }
        }
        for name in ["escape/secret.txt", "escape", "sub", "missing", "missing/x", "sub/\u{e9}t\u{e9}.txt/x"] {
            let expected = root.open_file(&path(name)).unwrap_err().kind();
            for root in [&root, &ordinary] {
                assert_eq!(root.stamp(&path(name)).unwrap_err().kind(), expected, "{name}");
                assert_eq!(root.open_to_scan(&path(name)).unwrap_err().kind(), expected, "{name}");
            }
        }
    }

    #[test]
    fn after_the_clock_has_passed_every_write_gives_another_stamp() {
        let dir = tempfile::tempdir().unwrap();
        let name = dir.path().join("file");
        for round in 0..20u8 {
            // Neither the size nor, at once, the time tells the two apart.
            fs::write(&name, [round, 0]).unwrap();
            let stamp = file_stamp(&File::open(&name).unwrap()).unwrap();
            stamp.let_clock_pass();
            fs::write(&name, [round, 1]).unwrap();
            assert_ne!(file_stamp(&File::open(&name).unwrap()).unwrap(), stamp);
        }
        let old = FileStamp { size: 0, modified: 0, changed: 0, volume: 0, file_id: 0 };
        let started = std::time::Instant::now();
        old.let_clock_pass();
        FileStamp { changed: u64::MAX, ..old }.let_clock_pass();
        assert!(started.elapsed().as_millis() < 15, "nothing to wait for");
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
    fn moving_never_replaces_and_reports_why() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::write(at("a"), "a").unwrap();
        fs::write(at("b"), "b").unwrap();
        for durable in [false, true] {
            assert_eq!(move_new(&at("a"), &at("b"), durable).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(move_new(&at("none"), &at("c"), durable).unwrap_err().kind(), io::ErrorKind::NotFound);
        }
        fs::create_dir(at("dir")).unwrap();
        assert_eq!(move_new(&at("a"), &at("dir"), false).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(at("b")).unwrap(), "b");
        move_new(&at("a"), &at("dir/a"), false).unwrap();
        // The spelling of a folder changes with everything in it.
        move_new(&at("dir"), &at("Dir"), false).unwrap();
        assert_eq!(fs::canonicalize(at("dir")).unwrap().file_name().unwrap(), "Dir");
        assert_eq!(fs::read_to_string(at("Dir/a")).unwrap(), "a");

        let held = File::options().read(true).share_mode(1).open(at("b")).unwrap();
        let error = Error::io("could not move", at("b"))(move_new(&at("b"), &at("c"), false).unwrap_err());
        assert_eq!(error.kind(), ErrorKind::FileInUse);
        drop(held);
    }

    #[test]
    fn long_paths_work() {
        let dir = tempfile::tempdir().unwrap();
        let deep = (0..6).fold(dir.path().to_owned(), |path, _| path.join("x".repeat(60)));
        fs::create_dir_all(&deep).unwrap();
        assert!(deep.as_os_str().len() > 300);
        let at = |name: &str| deep.join(name);
        fs::write(at("a"), "a").unwrap();
        fs::write(at("b"), "b").unwrap();
        replace_file(&at("a"), &at("b")).unwrap();
        move_new(&at("b"), &at("c"), true).unwrap();
        assert_eq!(fs::read_to_string(at("c")).unwrap(), "a");
        assert!(free_space(&deep).unwrap() > 0);
        assert!(same_volume(&deep, dir.path()).unwrap());
        assert_eq!(keeps_order(&deep), keeps_order(dir.path()));
        assert_eq!(seek_penalty(&deep), seek_penalty(dir.path()));
    }

    #[test]
    fn written_out_files_keep_their_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let mut file = File::create(&path).unwrap();
        io::Write::write_all(&mut file, b"content").unwrap();
        write_out(&file).unwrap();
        drop(file);
        assert_eq!(fs::read_to_string(&path).unwrap(), "content");
        assert_eq!(keeps_order(&path), keeps_order(dir.path()));
        assert!(!keeps_order(Path::new(r"\\?\nonsense")));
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
