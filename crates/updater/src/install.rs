//! Swapping the staged files into the installation, with recovery.
//!
//! The journal is written before the first file is touched. Each original is
//! kept as a second hard link in the backup folder and then replaced by a single
//! rename, so every file of the installation exists at every moment. A file has
//! been swapped exactly when its staged copy is gone, which makes restoring
//! repeatable however often it is interrupted.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

use semver::Version;
use serde::{Deserialize, Serialize};
use udm_core::{Error, ErrorKind, OpContext, Phase, Progress, RelPath, Result};
use udm_platform::{is_link, replace_file};

use crate::APP_EXE;
use crate::bundle::unpack;
use crate::release::{Digests, ReleaseKeys, verify_manifest};

const POLL: Duration = Duration::from_millis(100);
/// Virus scanners briefly hold freshly written programs.
const RENAME_PATIENCE: Duration = Duration::from_secs(10);

/// The installation and the working folder beside it.
#[derive(Debug, Clone)]
pub struct Layout {
    install: PathBuf,
    work: PathBuf,
}

impl Layout {
    /// `install` must be a folder with a name; the working folder is
    /// `<install>.update` next to it.
    pub fn new(install: &Path) -> Result<Self> {
        let name = install.file_name().ok_or_else(|| {
            Error::new(ErrorKind::Unsupported, "the program cannot update itself at the top of a drive")
        })?;
        let mut work = name.to_owned();
        work.push(".update");
        Ok(Self { install: install.to_owned(), work: install.with_file_name(work) })
    }

    pub fn install(&self) -> &Path {
        &self.install
    }

    pub fn work(&self) -> &Path {
        &self.work
    }

    pub(crate) fn downloads(&self) -> PathBuf {
        self.work.join("download")
    }
    pub(crate) fn manifest(&self) -> PathBuf {
        self.work.join("release.json")
    }
    pub(crate) fn signature(&self) -> PathBuf {
        self.work.join("release.json.sig")
    }
    pub(crate) fn seen(&self) -> PathBuf {
        self.work.join("seen.json")
    }
    fn journal(&self) -> PathBuf {
        self.work.join("journal.json")
    }
    fn healthy(&self) -> PathBuf {
        self.work.join("healthy")
    }
    fn failure(&self) -> PathBuf {
        self.work.join("failed.json")
    }
    fn new_files(&self) -> PathBuf {
        self.work.join("new")
    }
    fn backup(&self) -> PathBuf {
        self.work.join("backup")
    }

    /// Held while staging or swapping. Released when the file is dropped or the
    /// process ends.
    pub(crate) fn lock(&self) -> Result<File> {
        fs::create_dir_all(&self.work).map_err(Error::io("could not create", &self.work))?;
        let path = self.work.join("lock");
        let file = OpenOptions::new().write(true).create(true).truncate(false).open(&path);
        let file = file.map_err(Error::io("could not open", &path))?;
        file.try_lock().map_err(|_| Error::new(ErrorKind::Busy, "an update is already in progress"))?;
        Ok(file)
    }

    /// The version that was tried last and did not start, if any.
    pub(crate) fn failed_version(&self) -> Option<Version> {
        read_failure(self).map(|failure| failure.version)
    }

    pub(crate) fn clear_staged(&self) -> Result<()> {
        remove_if_present(&self.manifest())?;
        remove_if_present(&self.signature())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum State {
    Swapping,
    AwaitingHealth,
}

#[derive(Debug, Serialize, Deserialize)]
struct Entry {
    path: RelPath,
    existed: bool,
}

/// Written by the updater of one version and read by the application of another,
/// so its format, and the names of the files in the working folder, must stay
/// readable: new fields have to be optional.
#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    /// The version being installed.
    version: Version,
    /// The version it replaces.
    previous: Version,
    state: State,
    files: Vec<Entry>,
}

impl Journal {
    /// Whether neither of its two versions is installed any more, because
    /// somebody ran an installer in between. Its backup must not be restored.
    fn is_obsolete(&self, current: &Version) -> bool {
        self.version != *current && self.previous != *current
    }
}

/// Remembers that an update had to be undone.
#[derive(Debug, Serialize, Deserialize)]
struct Failure {
    version: Version,
    /// The application has been told.
    reported: bool,
}

pub(crate) fn write_durably(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let save = |e| Error::io("could not save", path)(e);
    let mut file = File::create(&temporary).map_err(save)?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(save)?;
    drop(file);
    replace_file(&temporary, path)
}

fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::io("could not delete", path)(e)),
        _ => Ok(()),
    }
}

fn read_journal(layout: &Layout) -> Result<Option<Journal>> {
    let path = layout.journal();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io("could not read", &path)(e)),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| Error::malformed(format!("the update journal is damaged: {e}")))
}

/// Losing this record costs only a message, so damage counts as absence.
fn read_failure(layout: &Layout) -> Option<Failure> {
    serde_json::from_slice(&fs::read(layout.failure()).ok()?).ok()
}

fn write_failure(layout: &Layout, version: &Version, reported: bool) {
    let failure = Failure { version: version.clone(), reported };
    let bytes = serde_json::to_vec(&failure).map_err(|e| Error::internal(e.to_string()));
    if let Err(error) = bytes.and_then(|bytes| write_durably(&layout.failure(), &bytes)) {
        tracing::warn!(%error, "could not record that an update failed");
    }
}

fn write_journal(layout: &Layout, journal: &Journal) -> Result<()> {
    let bytes = serde_json::to_vec(journal).map_err(|e| Error::internal(e.to_string()))?;
    write_durably(&layout.journal(), &bytes)
}

fn retry(path: &Path, operation: impl Fn() -> Result<()>) -> Result<()> {
    let deadline = Instant::now() + RENAME_PATIENCE;
    loop {
        match operation() {
            Err(e)
                if Instant::now() < deadline
                    && matches!(e.kind(), ErrorKind::FileInUse | ErrorKind::PermissionDenied) =>
            {
                tracing::debug!(path = %path.display(), error = %e, "waiting for a file");
                thread::sleep(POLL);
            }
            other => return other,
        }
    }
}

/// Waits until no installed file is held open as a running program.
fn wait_until_closed(layout: &Layout, files: &[Entry], patience: Duration, ctx: &OpContext) -> Result<()> {
    let deadline = Instant::now() + patience;
    for entry in files.iter().filter(|e| e.existed) {
        let path = entry.path.to_native(layout.install());
        loop {
            ctx.check()?;
            match OpenOptions::new().write(true).open(&path) {
                Ok(_) => break,
                // Virus scanners delete programs they do not know.
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(e) if Instant::now() >= deadline => return Err(Error::io("still in use:", &path)(e)),
                Err(_) => thread::sleep(POLL),
            }
        }
    }
    Ok(())
}

/// Called with a step number before every change; tests use it to stop as if
/// the computer lost power there.
type Fault<'a> = &'a dyn Fn() -> Result<()>;

fn swap(layout: &Layout, journal: &Journal, fault: Fault) -> Result<()> {
    for entry in &journal.files {
        let installed = entry.path.to_native(layout.install());
        let staged = entry.path.to_native(&layout.new_files());
        let parent = installed.parent().unwrap_or(layout.install());
        fs::create_dir_all(parent).map_err(Error::io("could not create", parent))?;
        if entry.existed {
            let backup = entry.path.to_native(&layout.backup());
            let parent = backup.parent().unwrap_or(layout.work());
            fs::create_dir_all(parent).map_err(Error::io("could not create", parent))?;
            fault()?;
            // Some file systems have no hard links; a copy serves as well.
            if fs::hard_link(&installed, &backup).is_err() {
                fs::copy(&installed, &backup).map_err(Error::io("could not keep", &installed))?;
                File::options()
                    .write(true)
                    .open(&backup)
                    .and_then(|f| f.sync_all())
                    .map_err(Error::io("could not save", &backup))?;
            }
        }
        fault()?;
        retry(&installed, || replace_file(&staged, &installed))?;
    }
    Ok(())
}

/// Puts every swapped file back and forgets the update. The download is kept.
fn roll_back(layout: &Layout, journal: &Journal, fault: Fault) -> Result<()> {
    for entry in &journal.files {
        let installed = entry.path.to_native(layout.install());
        let swapped = !entry.path.to_native(&layout.new_files()).exists();
        if !swapped {
            continue;
        }
        fault()?;
        if entry.existed {
            let backup = entry.path.to_native(&layout.backup());
            if backup.exists() {
                retry(&installed, || replace_file(&backup, &installed))?;
            }
        } else {
            retry(&installed, || remove_if_present(&installed))?;
        }
    }
    fault()?;
    remove_if_present(&layout.journal())?;
    // Only now: a missing staged copy means "swapped" while there is a journal.
    tidy(&[layout.backup(), layout.new_files()]);
    Ok(())
}

/// Deletes working folders that are no longer needed. What cannot be deleted
/// now is deleted before the next update.
fn tidy(folders: &[PathBuf]) {
    for folder in folders {
        if let Err(e) = fs::remove_dir_all(folder)
            && e.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!(path = %folder.display(), error = %e, "left over after an update");
        }
    }
}

/// Accepts the new version. Removing the journal is the decision; the rest is
/// tidying that may be left for next time.
fn commit(layout: &Layout) -> Result<()> {
    remove_if_present(&layout.journal())?;
    let _ = remove_if_present(&layout.healthy());
    let _ = remove_if_present(&layout.failure());
    let _ = layout.clear_staged();
    tidy(&[layout.backup(), layout.new_files(), layout.downloads()]);
    Ok(())
}

fn marker_says(layout: &Layout, version: &Version) -> bool {
    fs::read_to_string(layout.healthy()).is_ok_and(|text| text.trim() == version.to_string())
}

/// What the application learns at start-up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    Normal,
    /// This start completes an update to the running version.
    Updated,
    /// An update stopped halfway: run [`crate::recovery_command`] and exit.
    Interrupted,
    /// This version did not start after it was installed, so the running one
    /// was brought back. Reported once.
    RolledBack(Version),
}

/// To be called by the application at every start, as soon as it is known to
/// work: after its data has been opened, and converted if needed. Until then the
/// updater is ready to bring the previous version back, which it also does when
/// the application ends or takes longer than [`ApplyRequest::start_patience`].
pub fn confirm_started(layout: &Layout, current: &Version) -> Result<Startup> {
    let Some(journal) = read_journal(layout)? else {
        let Some(failure) = read_failure(layout).filter(|failure| !failure.reported) else {
            return Ok(Startup::Normal);
        };
        write_failure(layout, &failure.version, true);
        return Ok(Startup::RolledBack(failure.version));
    };
    if journal.is_obsolete(current) {
        if let Ok(_lock) = layout.lock() {
            commit(layout)?;
        }
        return Ok(Startup::Normal);
    }
    if journal.state != State::AwaitingHealth || journal.version != *current {
        // While the updater is busy it is not interrupted, only unfinished.
        return Ok(if layout.lock().is_ok() { Startup::Interrupted } else { Startup::Normal });
    }
    write_durably(&layout.healthy(), current.to_string().as_bytes())?;
    // Normally the updater is waiting and finishes. If it died, finish here.
    if let Ok(_lock) = layout.lock() {
        commit(layout)?;
    }
    Ok(Startup::Updated)
}

/// Restores the previous version after an interrupted update, or accepts the
/// new one when it already reported a successful start. `current` is the
/// installed version, if known; an update that an installer has superseded
/// since is only cleaned up. Returns whether there was anything to do.
pub fn recover(layout: &Layout, current: Option<&Version>, patience: Duration, ctx: &OpContext) -> Result<bool> {
    let _lock = layout.lock()?;
    recover_locked(layout, current, patience, ctx)
}

fn recover_locked(layout: &Layout, current: Option<&Version>, patience: Duration, ctx: &OpContext) -> Result<bool> {
    let Some(journal) = read_journal(layout)? else { return Ok(false) };
    let accepted = journal.state == State::AwaitingHealth && marker_says(layout, &journal.version);
    if accepted || current.is_some_and(|current| journal.is_obsolete(current)) {
        commit(layout)?;
    } else {
        wait_until_closed(layout, &journal.files, patience, ctx)?;
        roll_back(layout, &journal, &|| Ok(()))?;
    }
    Ok(true)
}

/// A started program.
pub trait Running {
    fn has_exited(&mut self) -> bool;
    /// Ends it and waits until it is gone.
    fn stop(&mut self);
}

impl Running for Child {
    fn has_exited(&mut self) -> bool {
        !matches!(self.try_wait(), Ok(None))
    }

    fn stop(&mut self) {
        // It may have ended by itself in the meantime.
        let _ = self.kill();
        let _ = self.wait();
    }
}

/// How an update ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// The new version started and reported success.
    Updated,
    /// The new version did not report success, so the old one is back.
    Restored,
}

/// What [`apply`] needs.
pub struct ApplyRequest<'a> {
    pub layout: &'a Layout,
    pub keys: &'a ReleaseKeys,
    /// Version of the installed application.
    pub current: &'a Version,
    pub allow_downgrade: bool,
    /// How long to wait for the running application to close.
    pub close_patience: Duration,
    /// How long the new version may take to report a successful start.
    pub start_patience: Duration,
}

/// Verifies the staged release again, swaps it in, starts it and keeps it only
/// if it reports success. `start` launches the installed application.
pub fn apply(
    request: &ApplyRequest,
    start: impl FnOnce(&Path) -> io::Result<Box<dyn Running>>,
    ctx: &OpContext,
) -> Result<Applied> {
    let layout = request.layout;
    let _lock = layout.lock()?;
    recover_locked(layout, Some(request.current), request.close_patience, ctx)?;
    let journal = prepare(request, ctx)?;
    ctx.report(Progress::new(Phase::Installing));
    write_journal(layout, &journal)?;
    if let Err(error) = swap(layout, &journal, &|| Ok(())) {
        roll_back(layout, &journal, &|| Ok(()))?;
        return Err(error);
    }
    let journal = Journal { state: State::AwaitingHealth, ..journal };
    remove_if_present(&layout.healthy())?;
    write_journal(layout, &journal)?;

    let program = layout.install().join(APP_EXE);
    let healthy = match start(&program) {
        Ok(mut running) => {
            let deadline = Instant::now() + request.start_patience;
            loop {
                // Read the process state first, so a marker written just before
                // it exited is not missed.
                let exited = running.has_exited();
                if marker_says(layout, &journal.version) {
                    break true;
                }
                if exited || Instant::now() >= deadline {
                    running.stop();
                    break false;
                }
                thread::sleep(POLL);
            }
        }
        Err(error) => {
            tracing::warn!(%error, "the new version could not be started");
            false
        }
    };
    if healthy {
        commit(layout)?;
        Ok(Applied::Updated)
    } else {
        // First, so that the old version knows even if restoring it is
        // interrupted and finished later.
        write_failure(layout, &journal.version, false);
        wait_until_closed(layout, &journal.files, request.close_patience, ctx)?;
        roll_back(layout, &journal, &|| Ok(()))?;
        Ok(Applied::Restored)
    }
}

/// Everything that can be refused is refused here, before anything changes.
fn prepare(request: &ApplyRequest, ctx: &OpContext) -> Result<Journal> {
    let layout = request.layout;
    ctx.report(Progress::new(Phase::Verifying));
    let read = |path: PathBuf| fs::read(&path).map_err(Error::io("there is no staged update:", &path));
    let manifest = verify_manifest(request.keys, &read(layout.manifest())?, &read(layout.signature())?)?;
    if !request.allow_downgrade && !manifest.version.cmp_precedence(request.current).is_gt() {
        return Err(Error::new(ErrorKind::Conflict, "the staged update is not newer than the installed version"));
    }
    manifest.check_minimum(request.current)?;

    // One handle that others cannot write through, so that the bytes that are
    // verified are the bytes that are unpacked.
    let path = layout.downloads().join(&manifest.artifact.name);
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 1); // FILE_SHARE_READ
    let mut artifact = options.open(&path).map_err(Error::io("could not open", &path))?;
    let size = artifact.metadata().map_err(Error::io("could not inspect", &path))?.len();
    let mut digests = Digests::default();
    if size == manifest.artifact.size {
        digests.read(&artifact, || ctx.check())?;
    }
    if !digests.matches(&manifest.artifact) {
        return Err(Error::new(ErrorKind::Corrupted, "the staged update does not match its signed description"));
    }
    io::Seek::rewind(&mut artifact).map_err(Error::io("could not read", &path))?;

    for dir in [layout.new_files(), layout.backup()] {
        if let Err(e) = fs::remove_dir_all(&dir)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(Error::io("could not clear", &dir)(e));
        }
    }
    let mut paths = unpack(artifact, &layout.new_files(), || ctx.check())?;
    if !paths.iter().any(|p| p.as_str() == APP_EXE) {
        return Err(Error::malformed("the update package does not contain the application"));
    }
    // The application itself last: until then the old one can start and recover.
    paths.sort_by_key(|p| p.as_str() == APP_EXE);

    let files: Vec<Entry> = paths
        .into_iter()
        .map(|path| {
            let installed = path.to_native(layout.install());
            match fs::symlink_metadata(&installed) {
                Ok(m) if is_link(&m) || !m.is_file() => {
                    Err(Error::new(ErrorKind::UnsafePath, format!("{path} in the program folder is not a plain file")))
                }
                Ok(_) => Ok(Entry { path, existed: true }),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Entry { path, existed: false }),
                Err(e) => Err(Error::io("could not inspect", &installed)(e)),
            }
        })
        .collect::<Result<_>>()?;
    wait_until_closed(layout, &files, request.close_patience, ctx)?;
    Ok(Journal { version: manifest.version, previous: request.current.clone(), state: State::Swapping, files })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use udm_core::testkit::Tree;

    use super::*;

    fn old_tree() -> Tree {
        Tree::new().file(APP_EXE, "old app").file("lib/a.dll", "old lib").file("uninstall.exe", "keep")
    }

    fn new_tree() -> Tree {
        Tree::new().file(APP_EXE, "new app").file("lib/a.dll", "new lib").file("lib/b.dll", "added")
    }

    fn setup() -> (tempfile::TempDir, Layout, Journal) {
        let base = tempfile::tempdir().unwrap();
        let layout = Layout::new(&base.path().join("app")).unwrap();
        old_tree().write_to(layout.install());
        new_tree().write_to(&layout.new_files());
        let entry = |path: &str, existed| Entry { path: RelPath::parse(path).unwrap(), existed };
        let files = vec![entry("lib/a.dll", true), entry("lib/b.dll", false), entry(APP_EXE, true)];
        let journal =
            Journal { version: Version::new(2, 0, 0), previous: Version::new(1, 0, 0), state: State::Swapping, files };
        write_journal(&layout, &journal).unwrap();
        (base, layout, journal)
    }

    /// Fails at the `at`th change.
    fn stop_at(at: usize) -> impl Fn() -> Result<()> {
        let count = Cell::new(0);
        move || {
            count.set(count.get() + 1);
            if count.get() > at { Err(Error::internal("power lost")) } else { Ok(()) }
        }
    }

    #[test]
    fn an_interruption_at_any_step_restores_the_old_version() {
        // 5 steps to swap; after each of them recovery takes up to 4.
        for swapped in 0..=5 {
            for undone in 0..=4 {
                let (_base, layout, journal) = setup();
                let complete = swap(&layout, &journal, &stop_at(swapped)).is_ok();
                assert_eq!(complete, swapped == 5);
                // The application exists whatever happened.
                assert!(layout.install().join(APP_EXE).is_file());
                let _ = roll_back(&layout, &journal, &stop_at(undone));
                recover(&layout, None, Duration::ZERO, &OpContext::detached()).unwrap();
                assert_eq!(Tree::read_from(layout.install()), old_tree(), "{swapped} {undone}");
                assert!(!layout.journal().exists() && !layout.backup().exists() && !layout.new_files().exists());
            }
        }
    }

    #[test]
    fn an_installer_run_after_an_interrupted_update_is_not_undone() {
        for state in [State::Swapping, State::AwaitingHealth] {
            for through_the_app in [true, false] {
                let (_base, layout, journal) = setup();
                swap(&layout, &journal, &|| Ok(())).unwrap();
                write_journal(&layout, &Journal { state, ..journal }).unwrap();
                let installed = Tree::new().file(APP_EXE, "installed by hand").file("lib/a.dll", "third");
                installed.write_to(layout.install());
                let current = Version::new(3, 0, 0);
                if through_the_app {
                    assert_eq!(confirm_started(&layout, &current).unwrap(), Startup::Normal);
                } else {
                    recover(&layout, Some(&current), Duration::ZERO, &OpContext::detached()).unwrap();
                }
                assert!(!layout.journal().exists() && !layout.backup().exists());
                assert_eq!(fs::read_to_string(layout.install().join("lib/a.dll")).unwrap(), "third");
                assert_eq!(confirm_started(&layout, &current).unwrap(), Startup::Normal);
            }
        }
    }

    #[test]
    fn a_journal_written_by_another_version_can_be_read() {
        let (_base, layout, _) = setup();
        let written = r#"{"version":"2.0.0","previous":"1.0.0","state":"AwaitingHealth",
            "files":[{"path":"lib/a.dll","existed":true},{"path":"lib/b.dll","existed":false}],"later":"addition"}"#;
        fs::write(layout.work().join("journal.json"), written).unwrap();
        assert_eq!(confirm_started(&layout, &Version::new(2, 0, 0)).unwrap(), Startup::Updated);
    }

    #[test]
    fn startup_reports_interrupted_and_completed_updates() {
        let (_base, layout, journal) = setup();
        let version = journal.version.clone();
        assert_eq!(confirm_started(&layout, &Version::new(1, 0, 0)).unwrap(), Startup::Interrupted);
        swap(&layout, &journal, &|| Ok(())).unwrap();
        write_journal(&layout, &Journal { state: State::AwaitingHealth, ..journal }).unwrap();
        // The updater holds the lock: the marker is left for it.
        let lock = layout.lock().unwrap();
        assert_eq!(confirm_started(&layout, &version).unwrap(), Startup::Updated);
        assert!(layout.journal().exists() && marker_says(&layout, &version));
        drop(lock);
        // It died: the next start finishes the update.
        assert_eq!(confirm_started(&layout, &version).unwrap(), Startup::Updated);
        assert!(!layout.journal().exists() && !layout.backup().exists());
        assert_eq!(confirm_started(&layout, &version).unwrap(), Startup::Normal);
        assert_eq!(fs::read_to_string(layout.install().join(APP_EXE)).unwrap(), "new app");
    }
}
