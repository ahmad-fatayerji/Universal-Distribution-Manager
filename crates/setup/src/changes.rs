//! Every change an installation makes, remembered so that it can be taken back.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use udm_core::{Error, ErrorKind, Result};
use udm_platform::replace_file;
use windows_registry::Value;

use crate::entries::OLD_SUFFIX;
use crate::programs::{Busy, held};
use crate::registry;

/// Virus scanners briefly hold freshly written programs.
const PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 10_000 });
/// Far more than a shortcut needs.
const MAX_LINK: u64 = 1024 * 1024;

enum Undo {
    File(PathBuf),
    Folder(PathBuf),
    Move {
        from: PathBuf,
        to: PathBuf,
    },
    /// A new file was put here; what was there before is kept beside it.
    Put(PathBuf),
    Link {
        path: PathBuf,
        before: Option<Vec<u8>>,
    },
    Value {
        key: String,
        name: String,
        before: Option<Value>,
    },
    Key(String),
}

#[derive(Default)]
pub struct Changes {
    undo: Vec<Undo>,
    /// Kept, and deleted once everything else has worked.
    leftovers: Vec<PathBuf>,
}

/// Tries again for a while when another program has the file for a moment, as
/// long as `goes_on` says so.
pub fn patiently(goes_on: impl Fn() -> bool, operation: impl Fn() -> Result<()>) -> Result<()> {
    let until = Instant::now() + PATIENCE;
    loop {
        match operation() {
            Err(error)
                if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::FileInUse)
                    && Instant::now() < until
                    && goes_on() =>
            {
                thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

pub fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Whether anything has that name, also a link that leads nowhere.
fn there(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Removing what is not there is fine.
pub fn remove_file(path: &Path) -> Result<()> {
    patiently(
        || true,
        || match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::io("could not delete", path)(error)),
            _ => Ok(()),
        },
    )
}

/// Puts `from` in the place of `to` in one step. Does not wait for a program
/// that runs, which the person has to close first.
fn put(from: &Path, to: &Path, goes_on: impl Fn() -> bool) -> Result<()> {
    let done = patiently(|| goes_on() && !held(to), || replace_file(from, to));
    done.map_err(|error| if held(to) { Busy::Open.error() } else { error })
}

impl Changes {
    /// Makes `folder` and whatever above it is missing.
    pub fn create_folder(&mut self, folder: &Path) -> Result<()> {
        let mut missing: Vec<&Path> = folder.ancestors().take_while(|path| !path.exists()).collect();
        missing.reverse();
        for path in missing {
            fs::create_dir(path).map_err(Error::io("could not create folder", path))?;
            self.undo.push(Undo::Folder(path.to_owned()));
        }
        Ok(())
    }

    /// A new file at `path`, in place of one that was cut off earlier.
    pub fn new_file(&mut self, path: &Path) -> Result<File> {
        remove_file(path)?;
        let file = File::create_new(path).map_err(Error::io("could not save", path))?;
        self.undo.push(Undo::File(path.to_owned()));
        Ok(file)
    }

    /// Moves a file out of the way, to be deleted at the very end.
    pub fn set_aside(&mut self, path: &Path) -> Result<()> {
        if !there(path) {
            return Ok(());
        }
        let aside = beside(path, OLD_SUFFIX);
        remove_file(&aside)?;
        patiently(|| true, || replace_file(path, &aside))?;
        self.undo.push(Undo::Move { from: path.to_owned(), to: aside.clone() });
        self.leftovers.push(aside);
        Ok(())
    }

    /// Gives the file at `place` a second name before [`put_in_place`] replaces
    /// it, so that a whole file is there at every moment, also if the computer
    /// loses power in between.
    ///
    /// [`put_in_place`]: Self::put_in_place
    pub fn keep(&mut self, place: &Path) -> Result<()> {
        let kept = beside(place, OLD_SUFFIX);
        if there(place) {
            remove_file(&kept)?;
        } else if there(&kept) {
            // A setup lost power where the file system knows no second names.
            patiently(|| true, || replace_file(&kept, place))?;
        } else {
            return Ok(());
        }
        // A file made read-only cannot be replaced, only moved away.
        let fixed = fs::symlink_metadata(place).is_ok_and(|metadata| metadata.permissions().readonly());
        if fixed || fs::hard_link(place, &kept).is_err() {
            return self.set_aside(place);
        }
        self.undo.push(Undo::File(kept.clone()));
        self.leftovers.push(kept);
        Ok(())
    }

    /// Puts `new` at `place`, see [`keep`](Self::keep).
    pub fn put_in_place(&mut self, new: &Path, place: &Path, goes_on: impl Fn() -> bool) -> Result<()> {
        // Windows lets the name of a program that runs go to another file if
        // the program has a second one.
        if held(place) {
            return Err(Busy::Open.error());
        }
        put(new, place, goes_on)?;
        self.undo.push(Undo::Put(place.to_owned()));
        // Started at this very moment.
        if held(&beside(place, OLD_SUFFIX)) { Err(Busy::Open.error()) } else { Ok(()) }
    }

    /// Remembers the shortcut at `path` before it is written or removed.
    pub fn keep_link(&mut self, path: &Path) -> Result<()> {
        let before = match File::open(path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(MAX_LINK + 1).read_to_end(&mut bytes).map_err(Error::io("could not read", path))?;
                if bytes.len() as u64 > MAX_LINK {
                    return Err(Error::new(ErrorKind::Io, format!("{} is not a shortcut", path.display())));
                }
                Some(bytes)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(Error::io("could not read", path)(error)),
        };
        self.undo.push(Undo::Link { path: path.to_owned(), before });
        Ok(())
    }

    pub fn remove_link(&mut self, path: &Path) -> Result<()> {
        self.keep_link(path)?;
        remove_file(path)
    }

    /// Remembers one value, and which keys do not exist yet.
    fn keep_value(&mut self, key: &str, name: &str) {
        let mut missing = Vec::new();
        let mut at = key;
        while !registry::exists(at) {
            missing.push(at.to_owned());
            let Some((parent, _)) = at.rsplit_once('\\') else { break };
            at = parent;
        }
        self.undo.extend(missing.into_iter().rev().map(Undo::Key));
        self.undo.push(Undo::Value { key: key.into(), name: name.into(), before: registry::read(key, name) });
    }

    pub fn set(&mut self, key: &str, name: &str, value: impl Into<Value>) -> Result<()> {
        self.keep_value(key, name);
        registry::write(key, name, &value.into())
    }

    pub fn unset(&mut self, key: &str, name: &str) -> Result<()> {
        if registry::read(key, name).is_some() {
            self.keep_value(key, name);
            registry::remove_value(key, name)?;
        }
        Ok(())
    }

    /// Everything worked: what was kept can go.
    pub fn commit(self) {
        for path in self.leftovers {
            if let Err(error) = remove_file(&path) {
                tracing::warn!(%error, "an old file is left beside the new one");
            }
        }
    }

    /// Takes every change back, newest first, and goes on past what fails.
    pub fn roll_back(self) -> Result<()> {
        let mut first = Ok(());
        for step in self.undo.into_iter().rev() {
            let done = match step {
                Undo::File(path) => remove_file(&path),
                // Only if it is empty, as it was when it was made.
                Undo::Folder(path) => {
                    let _ = fs::remove_dir(path);
                    Ok(())
                }
                // Missing only if it is back already.
                Undo::Move { from, to } if there(&to) => put(&to, &from, || true),
                Undo::Move { .. } => Ok(()),
                Undo::Put(place) => match beside(&place, OLD_SUFFIX) {
                    kept if there(&kept) => put(&kept, &place, || true),
                    _ => remove_file(&place),
                },
                Undo::Link { path, before: None } => remove_file(&path),
                Undo::Link { path, before: Some(bytes) } => {
                    fs::write(&path, bytes).map_err(Error::io("could not put back", &path))
                }
                Undo::Value { key, name, before: Some(value) } => registry::write(&key, &name, &value),
                Undo::Value { key, name, before: None } => registry::remove_value(&key, &name),
                Undo::Key(key) => registry::remove_if_empty(&key),
            };
            first = first.and(done);
        }
        first
    }
}
