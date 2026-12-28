//! Installing and updating: the new files are written beside their places, then
//! everything is swapped in, and whatever goes wrong on the way is taken back.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};

use semver::Version;
use udm_core::{Error, ErrorKind, OpContext, Phase, Progress, Result};

use crate::changes::{Changes, beside};
use crate::entries::{self, Choices, FILE_TYPES, NEW_SUFFIX, RUN_NAME, inside};
use crate::package::Package;
use crate::places::Places;
use crate::registry::{self, DEFAULT};
use crate::{APP, HELPERS, shortcut};

/// Kept free beyond the files themselves.
const HEADROOM: u64 = 8 * 1024 * 1024;

/// The points at which an installation can be stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Folder,
    Unpack(usize),
    Journal,
    SetAside(usize),
    Place(usize),
    StartMenu,
    Desktop,
    Listing,
    Startup,
    FileTypes,
    Finish,
}

type Hook<'a> = dyn FnMut(Step) -> Result<()> + 'a;

/// The folder the updater works in, beside the installation.
pub fn update_folder(folder: &Path) -> Option<PathBuf> {
    let mut name = folder.file_name()?.to_owned();
    name.push(".update");
    Some(folder.with_file_name(name))
}

/// Held so that the updater does not swap files at the same time.
struct UpdaterLock {
    file: Option<File>,
    path: PathBuf,
    made_file: bool,
    /// Folders that were not there, the outermost last.
    made_folders: Vec<PathBuf>,
}

impl UpdaterLock {
    fn hold(folder: &Path) -> Result<Self> {
        let work = update_folder(folder)
            .ok_or_else(|| Error::new(ErrorKind::NotPossible, "UDM cannot be at the top of a drive"))?;
        let made_folders = work.ancestors().take_while(|path| !path.exists()).map(Path::to_owned).collect();
        fs::create_dir_all(&work).map_err(Error::io("could not create", &work))?;
        let path = work.join("lock");
        let made_file = !path.exists();
        let file = OpenOptions::new().write(true).create(true).truncate(false).open(&path);
        let mut lock = Self { file: None, path, made_file, made_folders };
        let file = file.map_err(Error::io("could not open", &lock.path))?;
        if file.try_lock().is_err() {
            // Somebody else's: nothing of it is removed.
            lock.made_file = false;
            lock.made_folders.clear();
            return Err(Error::new(ErrorKind::FileInUse, "an update of UDM is being put in place"));
        }
        lock.file = Some(file);
        Ok(lock)
    }
}

impl Drop for UpdaterLock {
    fn drop(&mut self) {
        drop(self.file.take());
        if self.made_file {
            let _ = fs::remove_file(&self.path);
        }
        // Only those that are still empty.
        for folder in &self.made_folders {
            let _ = fs::remove_dir(folder);
        }
    }
}

/// Whether a program cannot be written to because it runs.
fn held(path: &Path) -> bool {
    match OpenOptions::new().append(true).open(path) {
        Ok(_) => false,
        Err(error) => match error.raw_os_error() {
            Some(32 | 33) => true,
            // A file made read-only is not one that runs.
            Some(5) => fs::metadata(path).is_ok_and(|metadata| !metadata.permissions().readonly()),
            _ => false,
        },
    }
}

fn open_programs(folder: &Path) -> bool {
    [APP].into_iter().chain(HELPERS).any(|name| held(&folder.join(name)))
}

pub fn programs_in_use(folder: &Path) -> bool {
    let updating = update_folder(folder).is_some_and(|work| {
        let lock = OpenOptions::new().write(true).open(work.join("lock"));
        lock.is_ok_and(|file| file.try_lock().is_err())
    });
    updating || open_programs(folder)
}

pub fn still_open() -> Error {
    Error::new(ErrorKind::FileInUse, "UDM is still open")
}

/// Puts `package` into `choices.folder`. When it fails or is cancelled, the
/// computer is as it was.
pub fn install(
    places: &Places,
    package: &Package,
    version: &Version,
    choices: &Choices,
    ctx: &OpContext,
) -> Result<()> {
    install_with(places, package, version, choices, ctx, &mut |_| Ok(()))
}

pub fn install_with(
    places: &Places,
    package: &Package,
    version: &Version,
    choices: &Choices,
    ctx: &OpContext,
    hook: &mut Hook,
) -> Result<()> {
    let folder = &choices.folder;
    if !entries::accepts(folder) {
        return Err(Error::new(ErrorKind::NotPossible, "Choose an empty folder for UDM."));
    }
    let _lock = UpdaterLock::hold(folder)?;
    if open_programs(folder) {
        return Err(still_open());
    }
    let needed = package.total_bytes() + HEADROOM;
    let available = udm_platform::free_space(folder)?;
    if available < needed {
        return Err(Error::InsufficientSpace { needed, available });
    }
    let mut changes = Changes::default();
    let done = write(places, package, version, choices, ctx, hook, &mut changes);
    match done {
        Ok(()) => {
            changes.commit();
            notify_shell();
            Ok(())
        }
        Err(error) => match changes.roll_back() {
            Ok(()) => Err(error),
            // Said instead of "nothing was changed".
            Err(undo) => {
                let detail = format!("{error}; and not everything could be put back: {undo}");
                Err(Error::new(ErrorKind::RecoveryRequired, detail))
            }
        },
    }
}

fn write(
    places: &Places,
    package: &Package,
    version: &Version,
    choices: &Choices,
    ctx: &OpContext,
    hook: &mut Hook,
    changes: &mut Changes,
) -> Result<()> {
    let folder = &choices.folder;
    let mut step = |step| {
        hook(step)?;
        ctx.check()
    };
    step(Step::Folder)?;
    changes.create_folder(folder)?;

    let total = package.total_bytes();
    let mut written = 0;
    let files = package.files();
    for (at, (name, _)) in files.iter().enumerate() {
        step(Step::Unpack(at))?;
        let path = beside(&folder.join(name), NEW_SUFFIX);
        let mut file = changes.new_file(&path)?;
        package.write(name, &mut file, ctx, |bytes| {
            written += bytes;
            let mut progress = Progress::new(Phase::Rebuilding);
            (progress.done_bytes, progress.total_bytes) = (written, Some(total));
            ctx.report(progress);
        })?;
        file.sync_all().map_err(Error::io("could not save", &path))?;
    }

    // These files replace whatever a self-update left unfinished. Without its
    // journal the app does not try to restore the version from before that.
    step(Step::Journal)?;
    if let Some(work) = update_folder(folder) {
        changes.set_aside(&work.join("journal.json"))?;
    }
    if open_programs(folder) {
        return Err(still_open());
    }
    let report = |done: u64| {
        let mut progress = Progress::new(Phase::Installing);
        (progress.done_items, progress.total_items) = (done, Some(files.len() as u64 + 5));
        ctx.report(progress);
    };
    for (at, (name, _)) in files.iter().enumerate() {
        let place = folder.join(name);
        step(Step::SetAside(at))?;
        changes.set_aside(&place)?;
        step(Step::Place(at))?;
        changes.move_file(&beside(&place, NEW_SUFFIX), &place)?;
        report(at as u64 + 1);
    }

    let app = folder.join(APP);
    let count = files.len() as u64;
    step(Step::StartMenu)?;
    let menu = Places::link_in(&places.start_menu);
    fs::create_dir_all(&places.start_menu).map_err(Error::io("could not create", &places.start_menu))?;
    changes.keep_link(&menu)?;
    shortcut::write(&menu, &app)?;
    report(count + 1);

    step(Step::Desktop)?;
    let desktop = Places::link_in(&places.desktop);
    if choices.desktop {
        changes.keep_link(&desktop)?;
        shortcut::write(&desktop, &app)?;
    } else if shortcut::target(&desktop).is_some_and(|to| inside(&to, folder)) {
        changes.remove_link(&desktop)?;
    }
    report(count + 2);

    step(Step::Listing)?;
    list(places, version, folder, changes)?;
    report(count + 3);

    step(Step::Startup)?;
    let run = places.run_key();
    if choices.startup {
        let command = format!("{} --background", quoted(&app)?);
        changes.set(&run, RUN_NAME, command.as_str())?;
    } else if entries::starts_from(&run, RUN_NAME, folder) {
        changes.unset(&run, RUN_NAME)?;
    }
    report(count + 4);

    step(Step::FileTypes)?;
    file_types(places, &app, choices.file_types, changes)?;
    report(count + 5);
    step(Step::Finish)
}

/// A path between quotes, as command lines in the registry have it.
fn quoted(path: &Path) -> Result<String> {
    Ok(format!("\"{}\"", text(path)?))
}

fn text(path: &Path) -> Result<&str> {
    let unusable = || Error::new(ErrorKind::NotPossible, "the name of this folder cannot be listed in Windows");
    path.to_str().ok_or_else(unusable)
}

/// The entry under installed apps.
fn list(places: &Places, version: &Version, folder: &Path, changes: &mut Changes) -> Result<()> {
    let key = places.uninstall_key();
    let app = folder.join(APP);
    for (name, value) in [
        ("DisplayName", "UDM".to_string()),
        ("DisplayVersion", version.to_string()),
        ("DisplayIcon", text(&app)?.to_string()),
        ("InstallLocation", text(folder)?.to_string()),
        ("UninstallString", format!("{} --uninstall", quoted(&app)?)),
    ] {
        changes.set(&key, name, value.as_str())?;
    }
    changes.set(&key, "NoModify", 1u32)?;
    changes.set(&key, "NoRepair", 1u32)
}

/// Opening such a file only shows it in the app; nothing is applied without
/// confirmation there.
fn file_types(places: &Places, app: &Path, wanted: bool, changes: &mut Changes) -> Result<()> {
    let folder = app.parent().unwrap_or(app);
    for (extension, class, description) in FILE_TYPES {
        let command = entries::command_key(places, class);
        if wanted {
            changes.set(&places.class_key(class), DEFAULT, description)?;
            let icon = format!("{},0", text(app)?);
            changes.set(&places.class_key(&format!(r"{class}\DefaultIcon")), DEFAULT, icon.as_str())?;
            let open = format!("{} \"%1\"", quoted(app)?);
            changes.set(&command, DEFAULT, open.as_str())?;
            changes.set(&places.class_key(extension), DEFAULT, class)?;
        } else if entries::starts_from(&command, DEFAULT, folder) {
            if registry::read_text(&places.class_key(extension), DEFAULT).as_deref() == Some(class) {
                changes.unset(&places.class_key(extension), DEFAULT)?;
                registry::remove_if_empty(&places.class_key(extension))?;
            }
            for part in [r"\shell\open\command", r"\DefaultIcon", ""] {
                changes.unset(&places.class_key(&format!("{class}{part}")), DEFAULT)?;
            }
            for part in [r"\shell\open\command", r"\shell\open", r"\shell", r"\DefaultIcon", ""] {
                registry::remove_if_empty(&places.class_key(&format!("{class}{part}")))?;
            }
        }
    }
    Ok(())
}

/// Explorer reads file types again.
pub fn notify_shell() {
    #[cfg(not(any(test, feature = "test-places")))]
    {
        use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
        // SAFETY: this event takes no items.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
}
