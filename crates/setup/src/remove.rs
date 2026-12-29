//! Uninstalling: only what was installed, by name. Never a recursive delete of
//! the installation folder, and never a folder of the user.

use std::fs;
use std::io;
use std::os::windows::fs::FileTypeExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use udm_core::{Error, ErrorKind, OpContext, Phase, Progress, Result};
use udm_platform::is_link;

use crate::changes::{beside, patiently, remove_file};
use crate::entries::{self, FILE_TYPES, NEW_SUFFIX, OLD_SUFFIX, RUN_NAME, inside, is_installed_at, within};
use crate::install::notify_shell;
use crate::places::Places;
use crate::programs::{self, Busy, Lock, remove_if_empty, update_folder};
use crate::registry::{self, DEFAULT};
use crate::{APP, HELPERS, shortcut};

/// What uninstalling starts its copy of the program in.
const COPY_PREFIX: &str = "udm-uninstall-";
/// Everything the updater keeps in its folder beside the installation, apart
/// from its lock. The folder could be the user's, with other things in it.
const UPDATER: [&str; 12] = [
    "new",
    "backup",
    "download",
    "udm-updater.exe",
    "journal.json",
    "journal.json.setup-old",
    "release.json",
    "release.json.sig",
    "seen.json",
    "healthy",
    "failed.json",
    "updater.log",
];
/// Everything UDM keeps in its two data folders. Only asked where a folder may
/// hold other things as well.
pub const DATA: [&str; 21] = [
    "udm.db",
    "udm.db-wal",
    "udm.db-shm",
    "udm.db-journal",
    "udm.lock",
    "folders",
    "outside",
    "window.txt",
    "sharing.dat",
    "offers.dat",
    "offers.damaged",
    "invitations.dat",
    "invitations.damaged",
    "speeds.json",
    "app-update.json",
    "logs",
    "history",
    "scan-cache.db",
    "scan-cache.db-wal",
    "scan-cache.db-shm",
    "scan-cache.db-journal",
];

/// The points at which uninstalling can be cut off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Entries,
    Data,
    Programs,
    Updater,
    App,
    Listing,
}

/// A file, or a folder with everything in it. A link goes, not what it leads to.
fn delete(path: &Path) -> Result<()> {
    let Ok(metadata) = fs::symlink_metadata(path) else { return Ok(()) };
    let remove = if metadata.is_dir() {
        fs::remove_dir_all
    } else if metadata.file_type().is_symlink_dir() {
        fs::remove_dir
    } else {
        return remove_file(path);
    };
    let remove = || match remove(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::io("could not delete", path)(error)),
        _ => Ok(()),
    };
    patiently(|| true, remove)
}

/// UDM's own data in `root`. Where that folder is really another one, on another
/// drive for example, or the program lies in it, there may be more in it than
/// ours, so only what is known goes.
fn delete_data(root: &Path, folder: &Path) -> Result<()> {
    let Ok(metadata) = fs::symlink_metadata(root) else { return Ok(()) };
    if !is_link(&metadata) && !within(folder, root) {
        return delete(root);
    }
    for name in DATA {
        delete(&root.join(name))?;
    }
    remove_if_empty(root);
    Ok(())
}

/// Removes the installation in `folder`, and UDM's own data when `data` says so.
/// Nothing is touched while something of it is at work. There is no way back from
/// the middle of it, so it is not cancelled once it has begun; whatever stopped
/// it, it can be done again until everything is gone.
pub fn uninstall(places: &Places, folder: &Path, data: bool, ctx: &OpContext) -> Result<()> {
    uninstall_with(places, folder, data, ctx, &mut |_| Ok(()))
}

pub fn uninstall_with(
    places: &Places,
    folder: &Path,
    data: bool,
    ctx: &OpContext,
    hook: &mut dyn FnMut(Step) -> Result<()>,
) -> Result<()> {
    ctx.check()?;
    // Now, because a folder that is gone has no other name to be found by.
    let folder = &*entries::long(folder);
    if !folder.is_absolute() || !(entries::has_app(folder) || is_installed_at(places, folder)) {
        return Err(Error::new(ErrorKind::NotFound, "there is no installation of UDM in that folder"));
    }
    let mut lock = Lock::hold(folder)?;
    if programs::is_open(places, folder, data) {
        return Err(Busy::Open.error());
    }
    let report = |done: u64| {
        let mut progress = Progress::new(Phase::CleaningUp);
        (progress.done_items, progress.total_items) = (done, Some(6));
        ctx.report(progress);
    };

    // First what starts it, so that nobody does in the middle of this.
    hook(Step::Entries)?;
    remove_entries(places, folder)?;
    notify_shell();
    report(1);
    hook(Step::Data)?;
    if data {
        for own in &places.data {
            delete_data(own, folder)?;
        }
    }
    report(2);
    hook(Step::Programs)?;
    let remove = |name: &str| -> Result<()> {
        let path = folder.join(name);
        remove_file(&beside(&path, NEW_SUFFIX))?;
        remove_file(&beside(&path, OLD_SUFFIX))?;
        remove_file(&path)
    };
    for name in HELPERS.into_iter().chain(["uninstall.exe"]) {
        remove(name)?;
    }
    report(3);
    hook(Step::Updater)?;
    if let Some(work) = update_folder(folder) {
        for name in UPDATER {
            delete(&work.join(name))?;
            remove_file(&work.join(format!("{name}.tmp")))?;
        }
    }
    lock.remove_at_the_end();
    report(4);
    // The app is what Windows starts to uninstall, and its entry is how a person
    // finds that: as long as they are there, this can be tried again.
    hook(Step::App)?;
    remove(APP)?;
    remove_if_empty(folder);
    drop(lock);
    report(5);
    hook(Step::Listing)?;
    if is_installed_at(places, folder) {
        registry::remove_tree(&places.uninstall_key())?;
    }
    report(6);
    Ok(())
}

/// What points to this installation; what points elsewhere stays.
fn remove_entries(places: &Places, folder: &Path) -> Result<()> {
    for links in [&places.start_menu, &places.desktop] {
        let link = Places::link_in(links);
        if shortcut::target(&link).is_some_and(|to| inside(&to, folder)) {
            remove_file(&link)?;
        }
    }
    if entries::starts_from(&places.run_key(), RUN_NAME, folder) {
        registry::remove_value(&places.run_key(), RUN_NAME)?;
    }
    for (extension, class, _) in FILE_TYPES {
        if !entries::starts_from(&entries::command_key(places, class), DEFAULT, folder) {
            continue;
        }
        let key = places.class_key(extension);
        if registry::read_text(&key, DEFAULT).as_deref() == Some(class) {
            registry::remove_value(&key, DEFAULT)?;
            registry::remove_if_empty(&key)?;
        }
        registry::remove_tree(&places.class_key(class))?;
    }
    Ok(())
}

/// Copies of the program from earlier uninstalls. One that still runs stays.
fn clear_copies(temp: &Path) {
    for entry in fs::read_dir(temp).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(COPY_PREFIX);
        // Not through a link, and only what a copy consists of.
        if ours && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = fs::remove_file(entry.path().join(APP));
            let _ = fs::remove_dir(entry.path());
        }
    }
}

/// A program that runs cannot delete itself: a copy of it in the temporary
/// folder, started with `arguments`, does the work.
pub fn continue_from_temp(places: &Places, program: &Path, arguments: &[std::ffi::OsString]) -> Result<()> {
    clear_copies(&places.temp);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_nanos()).unwrap_or_default();
    // A new folder, so that nothing that lies in the temporary folder is loaded
    // along with the program.
    let folder: PathBuf = places.temp.join(format!("{COPY_PREFIX}{}-{now}", std::process::id()));
    fs::create_dir_all(&places.temp).map_err(Error::io("could not create", &places.temp))?;
    fs::create_dir(&folder).map_err(Error::io("could not create", &folder))?;
    let copy = folder.join(APP);
    let started = fs::copy(program, &copy).map_err(Error::io("could not copy", &copy)).and_then(|_| {
        let command = Command::new(&copy).args(arguments).current_dir(&places.temp).spawn();
        command.map_err(Error::io("could not start", &copy))
    });
    if started.is_err() {
        clear_copies(&places.temp);
    }
    started.map(drop)
}
