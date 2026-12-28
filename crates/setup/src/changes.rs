//! Every change an installation makes, remembered so that it can be taken back.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use udm_core::{Error, ErrorKind, Result};
use windows_registry::Value;

use crate::entries::OLD_SUFFIX;
use crate::registry;

/// Virus scanners briefly hold freshly written programs.
const PATIENCE: Duration = Duration::from_secs(10);
/// Far more than a shortcut needs.
const MAX_LINK: u64 = 1024 * 1024;

enum Undo {
    File(PathBuf),
    Folder(PathBuf),
    Move { from: PathBuf, to: PathBuf },
    Link { path: PathBuf, before: Option<Vec<u8>> },
    Value { key: String, name: String, before: Option<Value> },
    Key(String),
}

#[derive(Default)]
pub struct Changes {
    undo: Vec<Undo>,
    /// Set aside, and deleted once everything else has worked.
    leftovers: Vec<PathBuf>,
}

/// Tries again for a while when another program has the file for a moment.
pub fn patiently<T>(operation: impl Fn() -> io::Result<T>) -> io::Result<T> {
    let until = Instant::now() + PATIENCE;
    loop {
        match operation() {
            // Access denied, sharing and lock violations.
            Err(error) if matches!(error.raw_os_error(), Some(5 | 32 | 33)) && Instant::now() < until => {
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

fn remove_file(path: &Path) -> Result<()> {
    match patiently(|| fs::remove_file(path)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::io("could not delete", path)(error)),
        _ => Ok(()),
    }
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

    pub fn move_file(&mut self, from: &Path, to: &Path) -> Result<()> {
        patiently(|| fs::rename(from, to)).map_err(Error::io("could not replace", to))?;
        self.undo.push(Undo::Move { from: from.to_owned(), to: to.to_owned() });
        Ok(())
    }

    /// Moves a file out of the way, to be deleted at the very end.
    pub fn set_aside(&mut self, path: &Path) -> Result<()> {
        if !path.exists() {
            return Ok(());
        }
        let aside = beside(path, OLD_SUFFIX);
        remove_file(&aside)?;
        self.move_file(path, &aside)?;
        self.leftovers.push(aside);
        Ok(())
    }

    /// Remembers the shortcut at `path` before it is written or removed.
    pub fn keep_link(&mut self, path: &Path) -> Result<()> {
        let before = match File::open(path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(MAX_LINK + 1).read_to_end(&mut bytes).map_err(Error::io("could not read", path))?;
                if bytes.len() as u64 > MAX_LINK {
                    let detail = format!("{} is not a shortcut", path.display());
                    return Err(Error::new(ErrorKind::Conflict, detail));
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

    /// Everything worked: what was set aside can go.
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
                Undo::Move { from, to } => {
                    patiently(|| fs::rename(&to, &from)).map_err(Error::io("could not put back", &from))
                }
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
