//! Watches folders and reports when a change has finished.
//!
//! Every watched folder has a registration of its own with the operating system,
//! and each notification carries the id of its registration. Notifications are
//! folded into one timestamp per folder, so memory does not grow with the number
//! of changes, and lost notifications affect only the folder they belong to.
//! A single registered file is simply looked at from time to time.

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded};
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, WatchPathConfig, Watcher};
use parking_lot::Mutex;
use udm_core::scope::ScopeMatcher;
use udm_core::{Error, ErrorKind, RelPath, Result};
use udm_platform::{FileStamp, file_stamp};

use crate::steam;

/// Timing of a [`FolderWatcher`].
#[derive(Debug, Clone, Copy)]
pub struct WatchConfig {
    /// A folder is settled after this long without a change.
    pub settle: Duration,
    /// How often folders are checked for having disappeared, returned or been
    /// replaced, which the operating system does not always report, and single
    /// files for having changed.
    pub poll: Duration,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self { settle: Duration::from_secs(30), poll: Duration::from_secs(5) }
    }
}

/// Reported on the watcher's thread. Paths are as given to
/// [`FolderWatcher::watch`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// Something changed; more may follow.
    Changed(PathBuf),
    /// No change for the settle period and Steam is not updating it.
    Settled(PathBuf),
    /// The folder is gone. It stays watched and reports `Changed` on return.
    Removed(PathBuf),
}

/// What is watched. Never changes, so it can be used without holding the lock.
struct Target {
    path: PathBuf,
    single_file: bool,
    scope: Option<ScopeMatcher>,
}

impl Target {
    /// The state of the file, or the identity of the folder. `None` when there
    /// is no such file or folder.
    fn stamp(&self) -> io::Result<Option<FileStamp>> {
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // Needed to open folders.
        // Asking for no access at all disturbs nobody else who uses the file.
        let opened = OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(&self.path);
        let file = match opened {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            opened => opened?,
        };
        if file.metadata()?.is_file() != self.single_file {
            return Ok(None);
        }
        let stamp = file_stamp(&file)?;
        // What happens inside a folder is reported by the operating system.
        Ok(Some(if self.single_file { stamp } else { FileStamp { size: 0, modified: 0, changed: 0, ..stamp } }))
    }

    /// Whether a notification is about something that is tracked. May look at
    /// the file system.
    fn concerns(&self, event: &Event) -> bool {
        !matches!(event.kind, EventKind::Access(_)) && event.paths.iter().any(|path| self.tracks(path, event.kind))
    }

    fn tracks(&self, path: &Path, kind: EventKind) -> bool {
        let Ok(inside) = path.strip_prefix(&self.path) else { return false };
        if inside.as_os_str().is_empty() {
            return true;
        }
        // Names that are not valid paths, such as the application's own working
        // folder, are never tracked.
        let Ok(inside) = RelPath::from_native(inside) else { return false };
        let Some(scope) = &self.scope else { return true };
        if scope.is_excluded(&inside) || scope.only().is_some_and(|only| !leads_to(&inside, only)) {
            return false;
        }
        // A folder counts as modified whenever an entry is added, even an
        // excluded one. Changes that matter are reported for themselves.
        !(matches!(kind, EventKind::Modify(ModifyKind::Any)) && path.is_dir())
    }
}

/// Whether `path` is one of the files or a folder above one.
fn leads_to(path: &RelPath, files: &[RelPath]) -> bool {
    files.iter().any(|file| {
        file.as_str().strip_prefix(path.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

struct Folder {
    target: Arc<Target>,
    /// What [`Target::stamp`] said last. `None` while the folder is gone.
    seen: Option<FileStamp>,
    /// The operating system stopped reporting changes.
    lost: bool,
    last_change: Option<Instant>,
    /// `Changed` has not been reported for the pending change yet.
    unannounced: bool,
}

impl Folder {
    /// Returns whether this starts a new change rather than extending one.
    fn touch(&mut self) -> bool {
        let first = self.last_change.replace(Instant::now()).is_none();
        self.unannounced |= first;
        first
    }
}

/// By registration id.
type Folders = Mutex<BTreeMap<u64, Folder>>;

/// The operating system's side.
struct Registrar {
    watcher: RecommendedWatcher,
    next_id: u64,
}

impl Registrar {
    /// Registers a folder. An earlier registration of the same path is replaced.
    fn register(&mut self, id: u64, target: &Target) -> notify::Result<()> {
        if target.single_file {
            return Ok(());
        }
        let flat = |only: &[RelPath]| only.iter().all(|path| path.parent().is_none());
        let mode = match &target.scope {
            Some(scope) if scope.only().is_some_and(flat) => RecursiveMode::NonRecursive,
            _ => RecursiveMode::Recursive,
        };
        self.watcher.watch_with(&target.path, WatchPathConfig::new(mode).with_user_data(id))
    }

    fn unregister(&mut self, target: &Target) {
        // Fails only if the operating system dropped it already.
        let _ = self.watcher.unwatch(&target.path);
    }
}

/// Watches any number of folders or files. Dropping it stops the thread.
pub struct FolderWatcher {
    folders: Arc<Folders>,
    /// Always locked before `folders`, and never while `folders` is held: the
    /// operating system's callback takes `folders`, and registering a path may
    /// wait for that callback.
    registrar: Arc<Mutex<Registrar>>,
    stop: Option<Sender<()>>,
    worker: Option<JoinHandle<()>>,
}

impl FolderWatcher {
    /// Starts watching nothing. `on_event` runs on the watcher's own thread and
    /// must not drop the watcher.
    pub fn new(config: WatchConfig, on_event: impl Fn(WatchEvent) + Send + 'static) -> Result<Self> {
        let folders = Arc::new(Folders::default());
        let (wake, woken) = bounded(1);
        let (stop, stopped) = bounded(0);
        let callback = {
            let folders = folders.clone();
            move |event| {
                if record(&folders, event) {
                    // A full channel already guarantees a wake-up.
                    let _ = wake.try_send(());
                }
            }
        };
        let watcher = notify::recommended_watcher(callback)
            .map_err(|e| Error::new(ErrorKind::Io, format!("could not start watching folders: {e}")))?;
        let registrar = Arc::new(Mutex::new(Registrar { watcher, next_id: 0 }));
        let worker = {
            let (folders, registrar) = (folders.clone(), registrar.clone());
            thread::Builder::new()
                .name("udm-watch".into())
                .spawn(move || run(config, &folders, &registrar, &woken, &stopped, &on_event))
                .map_err(Error::io("could not start watching", ""))?
        };
        Ok(Self { folders, registrar, stop: Some(stop), worker: Some(worker) })
    }

    /// Starts watching an existing folder or file. Changes to files outside
    /// `scope` are not reported and do not delay settling. Every change made
    /// after this returns is noticed. Watching a path again replaces its scope.
    pub fn watch(&self, path: &Path, scope: Option<ScopeMatcher>) -> Result<()> {
        let metadata = std::fs::metadata(path).map_err(Error::io("could not watch", path))?;
        let target = Target { path: path.to_owned(), single_file: metadata.is_file(), scope };
        // Taken before registering: if the folder is swapped in between, the
        // next check sees another identity and registers the new one.
        let seen = target.stamp().map_err(Error::io("could not watch", path))?;
        self.add(target, seen)
    }

    /// The same for a path where nothing may be yet, for example on a drive
    /// that is not connected. `Changed` is reported when it appears.
    pub fn watch_even_if_missing(&self, path: &Path, single_file: bool, scope: Option<ScopeMatcher>) -> Result<()> {
        let target = Target { path: path.to_owned(), single_file, scope };
        // What cannot be reached now is asked for again at every check.
        let seen = target.stamp().unwrap_or(None);
        self.add(target, seen)
    }

    fn add(&self, target: Target, seen: Option<FileStamp>) -> Result<()> {
        let target = Arc::new(target);
        let path = target.path.as_path();
        let mut registrar = self.registrar.lock();
        let id = registrar.next_id;
        registrar.next_id += 1;
        let folder = Folder { target: target.clone(), seen, lost: false, last_change: None, unannounced: false };
        self.folders.lock().insert(id, folder);
        // What is not there is registered when it appears.
        if let Some(Err(e)) = seen.map(|_| registrar.register(id, &target)) {
            self.folders.lock().remove(&id);
            return Err(Error::new(ErrorKind::Io, format!("could not watch {}: {e}", path.display())));
        }
        let mut folders = self.folders.lock();
        let old = folders.iter().find(|(other, f)| **other != id && f.target.path == path).map(|(other, _)| *other);
        // A change that is still pending must not be forgotten.
        if let Some(old) = old.and_then(|old| folders.remove(&old)).filter(|old| old.last_change.is_some())
            && let Some(folder) = folders.get_mut(&id)
        {
            folder.unannounced |= old.unannounced;
            folder.last_change = folder.last_change.max(old.last_change);
        }
        Ok(())
    }

    /// Stops watching. Unknown paths are ignored.
    pub fn unwatch(&self, path: &Path) {
        let mut registrar = self.registrar.lock();
        let removed = {
            let mut folders = self.folders.lock();
            let id = folders.iter().find(|(_, f)| f.target.path == path).map(|(id, _)| *id);
            id.and_then(|id| folders.remove(&id))
        };
        if let Some(folder) = removed {
            registrar.unregister(&folder.target);
        }
    }
}

impl Drop for FolderWatcher {
    fn drop(&mut self) {
        self.stop = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Folds one notification into its folder's state. Returns whether the worker
/// has something to do before its next deadline.
fn record(folders: &Folders, event: notify::Result<Event>) -> bool {
    let id = match &event {
        Ok(event) => event.user_data(),
        Err(error) => error.user_data(),
    };
    let Some(id) = id else { return false };
    let Some(target) = folders.lock().get(&id).map(|f| f.target.clone()) else { return false };
    let (changed, lost) = match &event {
        // Notifications were dropped: assume that something changed.
        Ok(event) if event.need_rescan() => (true, false),
        Ok(event) => {
            let gone = matches!(event.kind, EventKind::Remove(_)) && event.paths.contains(&target.path);
            (target.concerns(event), gone)
        }
        // The registration no longer works; the next check renews it.
        Err(_) => (true, true),
    };
    let mut folders = folders.lock();
    let Some(folder) = folders.get_mut(&id) else { return false };
    folder.lost |= lost;
    changed && folder.touch()
}

fn run(
    config: WatchConfig,
    folders: &Folders,
    registrar: &Mutex<Registrar>,
    woken: &Receiver<()>,
    stopped: &Receiver<()>,
    on_event: &dyn Fn(WatchEvent),
) {
    let mut next_poll = Instant::now() + config.poll;
    loop {
        let pending = |f: &Folder| f.seen.and(f.last_change);
        let due = folders.lock().values().filter_map(pending).min().map(|t| t + config.settle);
        let wait = due.map_or(next_poll, |due| due.min(next_poll)).saturating_duration_since(Instant::now());
        crossbeam_channel::select! {
            recv(stopped) -> _ => return,
            recv(woken) -> _ => {}
            default(wait) => {}
        }
        if stopped.try_recv() != Err(TryRecvError::Empty) {
            return;
        }
        if Instant::now() >= next_poll {
            check_presence(folders, registrar, on_event);
            next_poll = Instant::now() + config.poll;
        }
        announce(config.settle, folders, on_event);
    }
}

/// Notices folders that disappeared, returned or were swapped for another one,
/// and keeps the operating system watching whatever is at each path now.
fn check_presence(folders: &Folders, registrar: &Mutex<Registrar>, on_event: &dyn Fn(WatchEvent)) {
    let known: Vec<_> = folders.lock().iter().map(|(id, f)| (*id, f.target.clone())).collect();
    for (id, target) in known {
        // Any error but "not found" says nothing; ask again at the next check.
        let Ok(now) = target.stamp() else { continue };
        let differs = |f: &Folder| f.lost || f.seen != now;
        if !folders.lock().get(&id).is_some_and(differs) {
            continue;
        }
        // From here on `watch` and `unwatch` have to wait, so the folder is
        // either still wanted or no longer listed.
        let mut registrar = registrar.lock();
        let Some(seen) = folders.lock().get(&id).map(|f| f.seen) else { continue };
        // The old registration follows a folder that was moved away.
        registrar.unregister(&target);
        let failed = now.is_some() && registrar.register(id, &target).is_err();
        let mut locked = folders.lock();
        let Some(folder) = locked.get_mut(&id) else { continue };
        folder.seen = now;
        folder.lost = failed;
        if now.is_some() {
            folder.touch();
        } else {
            folder.last_change = None;
            folder.unannounced = false;
        }
        drop(locked);
        drop(registrar);
        if seen.is_some() && now.is_none() {
            on_event(WatchEvent::Removed(target.path.clone()));
        }
    }
}

fn announce(settle: Duration, folders: &Folders, on_event: &dyn Fn(WatchEvent)) {
    let mut changed = Vec::new();
    let mut quiet = Vec::new();
    for (id, folder) in folders.lock().iter_mut().filter(|(_, f)| f.seen.is_some()) {
        if std::mem::take(&mut folder.unannounced) {
            changed.push(folder.target.clone());
        }
        if let Some(at) = folder.last_change.filter(|at| at.elapsed() >= settle) {
            quiet.push((*id, folder.target.clone(), at));
        }
    }
    changed.into_iter().for_each(|target| on_event(WatchEvent::Changed(target.path.clone())));
    for (id, target, at) in quiet {
        // These look at the disk, so no lock is held. A folder that is gone is
        // left to the next check.
        let busy = !matches!(target.stamp(), Ok(Some(_))) || steam::is_updating(&target.path);
        let settled = match folders.lock().get_mut(&id) {
            Some(folder) if folder.last_change == Some(at) => {
                folder.last_change = busy.then(Instant::now);
                !busy
            }
            _ => false,
        };
        if settled {
            on_event(WatchEvent::Settled(target.path.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use udm_core::path::WORK_DIR;
    use udm_core::scope::TrackedScope;

    use super::*;

    /// Long enough for a busy computer to get through the changes of one test.
    const SETTLE: Duration = Duration::from_millis(500);

    fn watcher() -> (FolderWatcher, Receiver<WatchEvent>) {
        let (send, receive) = crossbeam_channel::unbounded();
        let config = WatchConfig { settle: SETTLE, poll: Duration::from_millis(50) };
        let watcher = FolderWatcher::new(config, move |event| drop(send.send(event))).unwrap();
        (watcher, receive)
    }

    fn next(events: &Receiver<WatchEvent>) -> WatchEvent {
        events.recv_timeout(Duration::from_secs(10)).expect("an event")
    }

    fn silent(events: &Receiver<WatchEvent>) {
        assert_eq!(events.recv_timeout(SETTLE * 2).ok(), None);
    }

    #[test]
    fn coalesces_changes_and_settles_once() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(WORK_DIR)).unwrap();
        let (watcher, events) = watcher();
        watcher.watch(dir.path(), None).unwrap();
        fs::write(dir.path().join(WORK_DIR).join("journal"), "own work").unwrap();
        silent(&events);

        let started = Instant::now();
        for i in 0..50 {
            fs::write(dir.path().join(format!("{i}.bin")), "x").unwrap();
        }
        assert_eq!(next(&events), WatchEvent::Changed(dir.path().into()));
        assert_eq!(next(&events), WatchEvent::Settled(dir.path().into()));
        assert!(started.elapsed() >= SETTLE);
        silent(&events);
    }

    #[test]
    fn a_folder_that_is_missing_at_first_is_watched_once_it_appears() {
        let dir = tempfile::tempdir().unwrap();
        let (watcher, events) = watcher();
        let folder = dir.path().join("later");
        watcher.watch_even_if_missing(&folder, false, None).unwrap();
        silent(&events);
        fs::create_dir(&folder).unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(folder.clone()));
        assert_eq!(next(&events), WatchEvent::Settled(folder.clone()));
        fs::write(folder.join("file"), "x").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(folder.clone()), "registered with the system by now");
        assert_eq!(next(&events), WatchEvent::Settled(folder));
        assert!(watcher.watch(&dir.path().join("never"), None).is_err());
    }

    #[test]
    fn survives_removal_and_return() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join("game");
        fs::create_dir(&folder).unwrap();
        let (watcher, events) = watcher();
        watcher.watch(&folder, None).unwrap();
        fs::remove_dir(&folder).unwrap();
        let mut event = next(&events);
        while event != WatchEvent::Removed(folder.clone()) {
            event = next(&events);
        }
        fs::create_dir(&folder).unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(folder.clone()));
        assert_eq!(next(&events), WatchEvent::Settled(folder.clone()));
        fs::write(folder.join("new"), "x").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(folder.clone()));
        watcher.unwatch(&folder);
        silent(&events);
    }

    #[test]
    fn waits_for_steam_to_finish() {
        let library = tempfile::tempdir().unwrap();
        let folder = crate::steam::tests::add_app(library.path(), 9, "G", "G", 1026);
        let (watcher, events) = watcher();
        watcher.watch(&folder, None).unwrap();
        fs::write(folder.join("data"), "x").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(folder.clone()));
        silent(&events);
        crate::steam::tests::add_app(library.path(), 9, "G", "G", 4);
        assert_eq!(next(&events), WatchEvent::Settled(folder.clone()));
    }

    #[test]
    fn single_files_and_clean_stop() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("image.iso");
        fs::write(&file, "1").unwrap();
        let (watcher, events) = watcher();
        watcher.watch(&file, None).unwrap();
        watcher.watch(&file, None).unwrap();
        fs::write(dir.path().join("other"), "x").unwrap();
        silent(&events);
        fs::write(&file, "2").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(file.clone()));
        drop(watcher);
        assert!(events.recv_timeout(Duration::from_secs(5)).is_err());
        let missing = dir.path().join("nothing");
        assert_eq!(self::watcher().0.watch(&missing, None).unwrap_err().kind(), ErrorKind::NotFound);
    }

    #[test]
    fn two_files_and_their_folder_are_watched_independently() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("deep/er")).unwrap();
        let (a, b) = (dir.path().join("a.iso"), dir.path().join("b.iso"));
        fs::write(&a, "1").unwrap();
        fs::write(&b, "1").unwrap();
        let (watcher, events) = watcher();
        watcher.watch(&a, None).unwrap();
        watcher.watch(&b, None).unwrap();
        fs::remove_file(&a).unwrap();
        while next(&events) != WatchEvent::Removed(a.clone()) {}
        fs::write(&b, "2").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(b.clone()));
        assert_eq!(next(&events), WatchEvent::Settled(b.clone()));
    }

    #[test]
    fn a_file_watch_does_not_replace_the_folder_watch() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("deep/er")).unwrap();
        let file = dir.path().join("a.iso");
        fs::write(&file, "1").unwrap();
        let (watcher, events) = watcher();
        watcher.watch(dir.path(), None).unwrap();
        watcher.watch(&file, None).unwrap();
        fs::write(dir.path().join("deep/er/x"), "1").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(dir.path().into()));
    }

    #[test]
    fn a_folder_replaced_by_another_one_is_still_watched() {
        let parent = tempfile::tempdir().unwrap();
        let folder = parent.path().join("game");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(parent.path().join("new")).unwrap();
        let (watcher, events) = watcher();
        watcher.watch(&folder, None).unwrap();
        fs::rename(&folder, parent.path().join("old")).unwrap();
        fs::rename(parent.path().join("new"), &folder).unwrap();
        // The replacement itself is a change, too.
        while next(&events) != WatchEvent::Settled(folder.clone()) {}
        fs::write(folder.join("x"), "1").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(folder.clone()));
    }

    #[test]
    fn changes_outside_the_scope_are_not_reported() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        fs::write(dir.path().join("sub/a.log"), "1").unwrap();
        let compile = |scope: TrackedScope| Some(scope.compile().unwrap());
        let logs = TrackedScope { only: None, exclude: vec!["**/*.log".into()] };
        let (watcher, events) = watcher();
        watcher.watch(dir.path(), compile(logs)).unwrap();
        fs::write(dir.path().join("sub/a.log"), "2").unwrap();
        fs::write(dir.path().join("sub/b.log"), "1").unwrap();
        silent(&events);
        fs::write(dir.path().join("sub/c.txt"), "1").unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(dir.path().into()));
        assert_eq!(next(&events), WatchEvent::Settled(dir.path().into()));

        // A new scope replaces the old one.
        let one = TrackedScope { only: Some(vec![RelPath::parse("sub/c.txt").unwrap()]), exclude: Vec::new() };
        watcher.watch(dir.path(), compile(one)).unwrap();
        fs::write(dir.path().join("sub/d.txt"), "1").unwrap();
        silent(&events);
        // Moving a folder away takes the files below it along.
        fs::rename(dir.path().join("sub"), dir.path().join("moved")).unwrap();
        assert_eq!(next(&events), WatchEvent::Changed(dir.path().into()));
    }

    #[test]
    fn lost_notifications_concern_only_their_own_folder() {
        let folders = Folders::default();
        for (id, path) in [(1, "C:/a"), (2, "C:/b")] {
            let target = Arc::new(Target { path: path.into(), single_file: false, scope: None });
            let folder = Folder { target, seen: None, lost: false, last_change: None, unannounced: false };
            folders.lock().insert(id, folder);
        }
        let mut rescan = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        rescan.attrs.set_user_data(1);
        assert!(record(&folders, Ok(rescan.clone())), "the worker must announce the change");
        assert!(!record(&folders, Ok(rescan)), "an extended change needs no wake-up");
        assert!(record(&folders, Err(notify::Error::generic("gone").set_user_data(2))));
        let state = |id| folders.lock().get(&id).map(|f| (f.last_change.is_some(), f.lost)).unwrap();
        assert_eq!((state(1), state(2)), ((true, false), (true, true)));
    }
}
