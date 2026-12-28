//! Uninstalling: only what was installed, by name. Never a recursive delete of
//! the installation folder, and never a folder of the user.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use udm_core::{Error, ErrorKind, OpContext, Phase, Progress, Result};

use crate::changes::{beside, patiently};
use crate::entries::{self, FILE_TYPES, NEW_SUFFIX, OLD_SUFFIX, RUN_NAME, inside, same};
use crate::install::{notify_shell, programs_in_use, still_open, update_folder};
use crate::places::Places;
use crate::registry::{self, DEFAULT};
use crate::{APP, HELPERS, shortcut};

/// What uninstalling starts its copy of the program in.
const COPY_PREFIX: &str = "udm-uninstall-";

/// Whether Windows lists the installation in `folder`: only that one may remove
/// itself, never a portable copy.
pub fn is_installed_at(places: &Places, folder: &Path) -> bool {
    entries::registered(places).is_some_and(|listed| same(&listed, folder))
}

fn delete(path: &Path) -> Result<()> {
    match patiently(|| fs::remove_file(path)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::io("could not delete", path)(error)),
        _ => Ok(()),
    }
}

fn delete_tree(folder: &Path) -> Result<()> {
    match patiently(|| fs::remove_dir_all(folder)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::io("could not delete", folder)(error)),
        _ => Ok(()),
    }
}

/// Removes the installation in `folder`, and UDM's own data when `data` says so.
/// Nothing is touched while a program of it is open. There is no way back from
/// the middle of it, so it is not cancelled once it has begun.
pub fn uninstall(places: &Places, folder: &Path, data: bool, ctx: &OpContext) -> Result<()> {
    ctx.check()?;
    if !folder.is_absolute() || !(entries::has_app(folder) || is_installed_at(places, folder)) {
        return Err(Error::new(ErrorKind::NotFound, "there is no installation of UDM in that folder"));
    }
    if programs_in_use(folder) {
        return Err(still_open());
    }
    let steps = 5 + u64::from(data);
    let report = |done: u64| {
        let mut progress = Progress::new(Phase::CleaningUp);
        (progress.done_items, progress.total_items) = (done, Some(steps));
        ctx.report(progress);
    };

    // The app goes last: as long as it is there, this can be tried again.
    let programs = HELPERS.into_iter().chain(["uninstall.exe", APP]);
    for (at, name) in programs.enumerate() {
        let path = folder.join(name);
        delete(&beside(&path, NEW_SUFFIX))?;
        delete(&beside(&path, OLD_SUFFIX))?;
        delete(&path)?;
        report(at as u64 / 2 + 1);
    }
    // Only if nothing of anybody else is in it.
    let _ = fs::remove_dir(folder);
    if let Some(work) = update_folder(folder) {
        delete_tree(&work)?;
    }
    report(3);
    remove_entries(places, folder)?;
    notify_shell();
    report(5);
    if data {
        for own in &places.data {
            delete_tree(own)?;
        }
        report(6);
    }
    Ok(())
}

/// What points to this installation; what points elsewhere stays.
fn remove_entries(places: &Places, folder: &Path) -> Result<()> {
    for links in [&places.start_menu, &places.desktop] {
        let link = Places::link_in(links);
        if shortcut::target(&link).is_some_and(|to| inside(&to, folder)) {
            delete(&link)?;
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
    if is_installed_at(places, folder) {
        registry::remove_tree(&places.uninstall_key())?;
    }
    Ok(())
}

/// A program that runs cannot delete itself: a copy of it in the temporary
/// folder, started with `arguments`, does the work. Copies of earlier times are
/// cleared away.
pub fn continue_from_temp(places: &Places, program: &Path, arguments: &[std::ffi::OsString]) -> Result<()> {
    if let Ok(entries) = fs::read_dir(&places.temp) {
        for entry in entries.flatten() {
            if entry.file_name().to_string_lossy().starts_with(COPY_PREFIX) {
                // One that still runs stays.
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_nanos()).unwrap_or_default();
    // A new folder, so that nothing that lies in the temporary folder is loaded
    // along with the program.
    let folder: PathBuf = places.temp.join(format!("{COPY_PREFIX}{}-{now}", std::process::id()));
    fs::create_dir_all(&places.temp).map_err(Error::io("could not create", &places.temp))?;
    fs::create_dir(&folder).map_err(Error::io("could not create", &folder))?;
    let copy = folder.join(APP);
    fs::copy(program, &copy).map_err(Error::io("could not copy", &copy))?;
    Command::new(&copy)
        .args(arguments)
        .current_dir(&places.temp)
        .spawn()
        .map_err(Error::io("could not start", &copy))?;
    Ok(())
}
