//! Installing and updating: the new files are written beside their places, then
//! everything is swapped in, and whatever goes wrong on the way is taken back.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use semver::Version;
use udm_core::{Error, ErrorKind, OpContext, Phase, Progress, Result};

use crate::changes::{Changes, beside};
use crate::entries::{self, Choices, FILE_TYPES, NEW_SUFFIX, RUN_NAME, State, inside, same};
use crate::package::Package;
use crate::places::Places;
use crate::programs::{self, Busy, Lock, update_folder};
use crate::registry::{self, DEFAULT};
use crate::{APP, shortcut};

/// Kept free beyond the files themselves.
const HEADROOM: u64 = 8 * 1024 * 1024;

/// The points at which an installation can be stopped, by a failure or by the
/// computer losing power.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Folder,
    Unpack(usize),
    /// The bytes are there, and nothing of it is in its place.
    Unpacked,
    Journal,
    Keep(usize),
    Place(usize),
    Listing,
    StartMenu,
    Desktop,
    Startup,
    FileTypes,
    Version,
    Finish,
}

type Hook<'a> = dyn FnMut(Step) -> Result<()> + 'a;

/// What is installed, and how.
#[derive(Clone, Copy)]
pub struct Order<'a> {
    pub places: &'a Places,
    pub package: &'a Package,
    pub version: &'a Version,
    pub choices: &'a Choices,
    /// Nothing is put in its place before, so that a person who sees setup work
    /// can still cancel it.
    pub not_before: Option<Instant>,
}

/// Puts the package into the chosen folder. When it fails or is cancelled, the
/// computer is as it was. A newer version there is a [`ErrorKind::Conflict`], and
/// something at work there [`ErrorKind::Busy`].
pub fn install(order: &Order, ctx: &OpContext) -> Result<()> {
    install_with(order, ctx, &mut |_| Ok(()))
}

pub fn install_with(order: &Order, ctx: &OpContext, hook: &mut Hook) -> Result<()> {
    // What Windows is told about the folder is read again by later versions.
    let choices = &Choices { folder: entries::long(&order.choices.folder), ..order.choices.clone() };
    let order = &Order { choices, ..*order };
    let Order { places, package, version, .. } = *order;
    let folder = &choices.folder;
    entries::check_folder(places, folder)?;
    let _lock = Lock::hold(folder)?;
    // Another setup may have been here since the person was asked.
    let found = entries::detect(places, version);
    if found.state == State::Newer && same(&found.folder, folder) {
        return Err(Error::new(ErrorKind::Conflict, "a newer version of UDM is installed"));
    }
    open_programs(places, folder)?;
    let needed = package.total_bytes() + HEADROOM;
    let available = udm_platform::free_space(folder)?;
    if available < needed {
        return Err(Error::InsufficientSpace { needed, available });
    }
    let mut changes = Changes::default();
    let done = write(order, ctx, hook, &mut changes);
    match done {
        Ok(()) => {
            changes.commit();
            notify_shell();
            Ok(())
        }
        Err(error) => match changes.roll_back() {
            // What fails after the person has cancelled is not worth a word.
            Ok(()) => Err(ctx.check().err().unwrap_or(error)),
            // Said instead of "nothing was changed".
            Err(undo) => {
                let detail = format!("{error}; and not everything could be put back: {undo}");
                Err(Error::new(ErrorKind::RecoveryRequired, detail))
            }
        },
    }
}

/// While the lock is held here, only a program can stand in the way.
fn open_programs(places: &Places, folder: &Path) -> Result<()> {
    if programs::is_open(places, folder, false) { Err(Busy::Open.error()) } else { Ok(()) }
}

fn write(order: &Order, ctx: &OpContext, hook: &mut Hook, changes: &mut Changes) -> Result<()> {
    let Order { places, package, version, choices, not_before } = *order;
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
    step(Step::Unpacked)?;
    while not_before.is_some_and(|then| Instant::now() < then) {
        ctx.check()?;
        thread::sleep(Duration::from_millis(10));
    }

    // These files replace whatever a self-update left unfinished. Without its
    // journal the app does not try to restore the version from before that.
    step(Step::Journal)?;
    open_programs(places, folder)?;
    if let Some(work) = update_folder(folder) {
        changes.set_aside(&work.join("journal.json"))?;
    }
    let count = files.len() as u64;
    let report = |done: u64| {
        let mut progress = Progress::new(Phase::Installing);
        (progress.done_items, progress.total_items) = (done, Some(count + 6));
        ctx.report(progress);
    };
    // The app itself last: until then the old one starts, and what it starts is
    // of its own version or newer.
    for (at, (name, _)) in files.iter().rev().enumerate() {
        let place = folder.join(name);
        step(Step::Keep(at))?;
        changes.keep(&place)?;
        step(Step::Place(at))?;
        changes.put_in_place(&beside(&place, NEW_SUFFIX), &place, || ctx.check().is_ok())?;
        report(at as u64 + 1);
    }

    // First, so that a setup that comes after a power cut finds the folder.
    let app = folder.join(APP);
    step(Step::Listing)?;
    list(places, folder, changes)?;
    report(count + 1);

    step(Step::StartMenu)?;
    let menu = Places::link_in(&places.start_menu);
    std::fs::create_dir_all(&places.start_menu).map_err(Error::io("could not create", &places.start_menu))?;
    changes.keep_link(&menu)?;
    shortcut::write(&menu, &app)?;
    report(count + 2);

    step(Step::Desktop)?;
    let desktop = Places::link_in(&places.desktop);
    if choices.desktop {
        changes.keep_link(&desktop)?;
        shortcut::write(&desktop, &app)?;
    } else if shortcut::target(&desktop).is_some_and(|to| inside(&to, folder)) {
        changes.remove_link(&desktop)?;
    }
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

    // Last: what is listed with this version is complete.
    step(Step::Version)?;
    changes.set(&places.uninstall_key(), "DisplayVersion", version.to_string().as_str())?;
    report(count + 6);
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

/// The entry under installed apps, apart from the version.
fn list(places: &Places, folder: &Path, changes: &mut Changes) -> Result<()> {
    let key = places.uninstall_key();
    let app = folder.join(APP);
    for (name, value) in [
        ("DisplayName", "UDM".to_string()),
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
