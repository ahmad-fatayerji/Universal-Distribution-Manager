//! Whether something of an installation is at work right now, and the lock by
//! which the updater and any number of setups keep out of each other's way.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use udm_core::{Error, ErrorKind, Result};

use crate::places::Places;
use crate::{APP, HELPERS};

/// Why nothing can be changed at the moment. Both end by themselves or by the
/// person, never by setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Busy {
    /// A program of the installation runs, or a UDM elsewhere uses the data.
    Open,
    /// An update of UDM or another setup is at work on the same folder.
    Changing,
}

impl Busy {
    pub fn error(self) -> Error {
        let detail = match self {
            Self::Open => "UDM is still open",
            Self::Changing => "an update of UDM or another setup is at work",
        };
        Error::new(ErrorKind::Busy, detail)
    }
}

/// Whether Windows holds `path` because it runs. Asked by opening it to write,
/// which changes nothing: opening it only to append is allowed even then.
pub fn held(path: &Path) -> bool {
    let opened = OpenOptions::new().write(true).open(path);
    opened.is_err_and(|error| matches!(error.raw_os_error(), Some(32 | 33)))
}

/// Whether somebody else has locked `file`.
fn locked(file: &Path) -> bool {
    OpenOptions::new().write(true).open(file).is_ok_and(|file| file.try_lock().is_err())
}

/// What keeps the installation in `folder` from being changed, and UDM's own
/// data from being deleted if `data` is to go too.
pub fn busy(places: &Places, folder: &Path, data: bool) -> Option<Busy> {
    if update_folder(folder).is_some_and(|work| locked(&work.join("lock"))) {
        return Some(Busy::Changing);
    }
    is_open(places, folder, data).then_some(Busy::Open)
}

/// The same for somebody who holds the [`Lock`].
pub fn is_open(places: &Places, folder: &Path, data: bool) -> bool {
    [APP].into_iter().chain(HELPERS).any(|name| held(&folder.join(name)))
        // Held by the engine for as long as it is open.
        || data && places.data.iter().any(|data| locked(&data.join("udm.lock")))
}

/// The folder the updater works in, beside the installation.
pub fn update_folder(folder: &Path) -> Option<PathBuf> {
    let mut name = folder.file_name()?.to_owned();
    name.push(".update");
    Some(folder.with_file_name(name))
}

/// The updater's own lock on an installation.
pub struct Lock {
    file: Option<File>,
    path: PathBuf,
    /// Removed again at the end.
    made_file: bool,
    /// The same, the outermost last.
    made_folders: Vec<PathBuf>,
}

impl Lock {
    pub fn hold(folder: &Path) -> Result<Self> {
        let work = update_folder(folder)
            .ok_or_else(|| Error::new(ErrorKind::NotPossible, "UDM cannot be at the top of a drive."))?;
        let mut tries = 0;
        loop {
            match Self::try_hold(&work) {
                // Whoever had it before has just removed the folder.
                Err(error) if error.kind() == ErrorKind::NotFound && tries < 10 => tries += 1,
                done => return done,
            }
        }
    }

    fn try_hold(work: &Path) -> Result<Self> {
        let made_folders = work.ancestors().take_while(|path| !path.exists()).map(Path::to_owned).collect();
        let mut lock = Self { file: None, path: work.join("lock"), made_file: false, made_folders };
        fs::create_dir_all(work).map_err(Error::io("could not create", work))?;
        let new = !lock.path.exists();
        let file = OpenOptions::new().write(true).create(true).truncate(false).open(&lock.path);
        let file = file.map_err(Error::io("could not open", &lock.path))?;
        if file.try_lock().is_err() {
            return Err(Busy::Changing.error());
        }
        lock.made_file = new;
        lock.file = Some(file);
        Ok(lock)
    }

    /// Together with the installation the folder of the updater goes, unless
    /// something is left in it.
    pub fn remove_at_the_end(&mut self) {
        self.made_file = true;
        let work = self.path.parent().map(Path::to_owned);
        if let Some(work) = work.filter(|work| !self.made_folders.contains(work)) {
            self.made_folders.insert(0, work);
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // While it is still held: whoever opens it later finds none and makes
        // one, and nobody holds a lock on a file that is gone.
        if self.made_file {
            let _ = fs::remove_file(&self.path);
        }
        drop(self.file.take());
        for folder in &self.made_folders {
            remove_if_empty(folder);
        }
    }
}

/// Removes a folder in which nothing is left. A link to a folder counts by what
/// is in that folder.
pub fn remove_if_empty(folder: &Path) {
    let empty = |folder: &Path| -> io::Result<bool> { Ok(fs::read_dir(folder)?.next().is_none()) };
    if empty(folder).unwrap_or(false) {
        let _ = fs::remove_dir(folder);
    }
}
