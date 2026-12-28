//! Listing a folder: names and attributes only, never following links.

use std::collections::HashSet;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use rayon::slice::ParallelSliceMut;
use udm_core::path::{PathProblem, WORK_DIR};
use udm_core::scope::ScopeMatcher;
use udm_core::{Error, ErrorKind, OpContext, RelPath, Result};
use udm_platform::{SafeRoot, is_link};

use crate::pool;

/// How many excluded files are named; the rest are only counted.
const MAX_EXCLUDED_EXAMPLES: usize = 20;

const ATTRIBUTE_READONLY: u32 = 0x1;

const LINK: &str = "it is a link or shortcut to another place, which is not followed";
const SPECIAL: &str = "it is not an ordinary file";
const COLLISION: &str = "its name differs only in upper or lower case or in accents from another name";

/// A tracked file as the directory listing shows it.
#[derive(Debug, Clone)]
pub(crate) struct Listed {
    pub path: RelPath,
    /// As the listing says, which can be out of date while a file is written.
    pub size: u64,
    pub read_only: bool,
}

#[derive(Debug, Default)]
pub(crate) struct Listing {
    /// Sorted by path.
    pub files: Vec<Listed>,
    /// Sorted. Folders with no tracked file or folder in them.
    pub empty_dirs: Vec<RelPath>,
    pub excluded_files: u64,
    pub excluded_examples: Vec<RelPath>,
    /// Paths left out on purpose (excluded or unsupported), folders included.
    pub ignored: Vec<String>,
    pub unsupported: Vec<(String, String)>,
}

impl Listing {
    fn unsupported(&mut self, path: String, reason: impl Into<String>) {
        self.ignored.push(path.clone());
        self.unsupported.push((path, reason.into()));
    }

    fn exclude(&mut self, path: RelPath) {
        self.excluded_files += 1;
        if self.excluded_examples.len() < MAX_EXCLUDED_EXAMPLES {
            self.excluded_examples.push(path);
        }
    }

    fn add(&mut self, mut other: Self) {
        self.files.append(&mut other.files);
        self.empty_dirs.append(&mut other.empty_dirs);
        self.excluded_files += other.excluded_files;
        self.excluded_examples.append(&mut other.excluded_examples);
        self.excluded_examples.truncate(MAX_EXCLUDED_EXAMPLES);
        self.ignored.append(&mut other.ignored);
        self.unsupported.append(&mut other.unsupported);
    }

    fn finish(mut self) -> Self {
        self.files.par_sort_unstable_by(|a, b| a.path.cmp(&b.path));
        self.empty_dirs.sort_unstable();
        self.excluded_examples.sort_unstable();
        self.unsupported.sort_unstable();
        self.ignored.sort_unstable();
        self
    }
}

/// A folder to be listed.
struct Folder {
    /// `None` for the root.
    path: Option<RelPath>,
    /// Its files are only counted.
    excluded: bool,
}

/// What a scan would and would not cover, without reading any file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Survey {
    pub tracked_files: u64,
    pub tracked_bytes: u64,
    pub excluded_files: u64,
    pub excluded_examples: Vec<RelPath>,
    /// Paths that cannot be tracked, with a plain reason.
    pub unsupported: Vec<(String, String)>,
}

/// Lists the folder and adds up what `scope` tracks and leaves out.
pub fn survey(root: &Path, scope: &ScopeMatcher, ctx: &OpContext) -> Result<Survey> {
    let listing = list(&SafeRoot::open(root)?, Some(scope), pool::threads(root), ctx)?;
    Ok(Survey {
        tracked_files: listing.files.len() as u64,
        tracked_bytes: listing.files.iter().map(|file| file.size).sum(),
        excluded_files: listing.excluded_files,
        excluded_examples: listing.excluded_examples,
        unsupported: listing.unsupported,
    })
}

/// Lists the folder on up to `threads` threads. With no `scope`, everything is
/// tracked. A scope that names files looks at just those.
pub(crate) fn list(root: &SafeRoot, scope: Option<&ScopeMatcher>, threads: usize, ctx: &OpContext) -> Result<Listing> {
    if let Some(scope) = scope
        && let Some(only) = scope.only()
    {
        return list_only(root, scope, only, threads, ctx);
    }
    let mut listing = Listing::default();
    let mut level = vec![Folder { path: None, excluded: false }];
    while !level.is_empty() {
        let listed = pool::for_each(&level, threads, |folder| list_folder(root, scope, folder, ctx))?;
        level.clear();
        for (found, mut folders) in listed {
            listing.add(found);
            level.append(&mut folders);
        }
    }
    Ok(listing.finish())
}

/// Lists one folder and returns the folders in it that are to be listed as well.
fn list_folder(
    root: &SafeRoot,
    scope: Option<&ScopeMatcher>,
    folder: &Folder,
    ctx: &OpContext,
) -> Result<(Listing, Vec<Folder>)> {
    ctx.check()?;
    let mut listing = Listing::default();
    let mut folders = Vec::new();
    let native = folder.path.as_ref().map_or_else(|| root.path().to_owned(), |path| root.native(path));
    let entries = std::fs::read_dir(&native).and_then(|entries| {
        // The name and attributes come with the listing: no file is opened.
        entries.map(|entry| entry.and_then(|e| Ok((e.file_name(), e.metadata()?)))).collect::<io::Result<Vec<_>>>()
    });
    let mut entries = match (entries, &folder.path) {
        (Ok(entries), _) => entries,
        (Err(error), None) => return Err(Error::io("could not list", &native)(error)),
        // It was there a moment ago, so the snapshot would mix two states.
        (Err(error), Some(path)) if error.kind() == io::ErrorKind::NotFound => {
            let message = format!("{path} disappeared while the folder was read");
            return Err(Error::new(ErrorKind::SourceChanged, message));
        }
        (Err(error), Some(path)) => {
            if !folder.excluded {
                listing.unsupported(path.to_string(), format!("it could not be read: {error}"));
            }
            return Ok((listing, folders));
        }
    };
    // Which of two colliding names is kept must not depend on the drive.
    entries.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));

    let mut names = HashSet::with_capacity(if folder.excluded { 0 } else { entries.len() });
    for (name, metadata) in entries {
        ctx.check()?;
        if folder.path.is_none() && name.eq_ignore_ascii_case(WORK_DIR) {
            continue;
        }
        // Junctions, symbolic links and cloud placeholders alike.
        let linked = is_link(&metadata);
        let shown = match &folder.path {
            Some(parent) => format!("{parent}/{}", name.to_string_lossy()),
            None => name.to_string_lossy().into_owned(),
        };
        let path = match name.to_str() {
            Some(_) => RelPath::parse(&shown).map_err(|error| error.problem),
            None => Err(PathProblem::NotUnicode),
        };
        let path = match path {
            Ok(path) => path,
            Err(problem) => {
                if !folder.excluded {
                    listing.unsupported(shown, problem.to_string());
                }
                continue;
            }
        };
        if folder.excluded || scope.is_some_and(|s| s.is_excluded(&path)) {
            if !folder.excluded {
                listing.ignored.push(shown);
            }
            if linked {
                continue;
            } else if metadata.is_dir() {
                folders.push(Folder { path: Some(path), excluded: true });
            } else {
                listing.exclude(path);
            }
        } else if !names.insert(name_key(&path)) {
            listing.unsupported(shown, COLLISION);
        } else if linked {
            listing.unsupported(shown, LINK);
        } else if metadata.is_dir() {
            folders.push(Folder { path: Some(path), excluded: false });
        } else {
            let read_only = is_read_only(metadata.file_attributes());
            listing.files.push(Listed { path, size: metadata.len(), read_only });
        }
    }
    if let Some(path) = &folder.path
        && !folder.excluded
        && listing.files.is_empty()
        && folders.iter().all(|f| f.excluded)
    {
        listing.empty_dirs.push(path.clone());
    }
    Ok((listing, folders))
}

/// What the names in one folder must differ in, see [`RelPath::collision_key`].
fn name_key(path: &RelPath) -> String {
    let name = path.file_name();
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    let key = path.collision_key();
    key.rsplit_once('/').map_or(key.clone(), |(_, name)| name.to_owned())
}

fn is_read_only(attributes: u32) -> bool {
    attributes & ATTRIBUTE_READONLY != 0
}

fn list_only(
    root: &SafeRoot,
    scope: &ScopeMatcher,
    only: &[RelPath],
    threads: usize,
    ctx: &OpContext,
) -> Result<Listing> {
    let mut paths: Vec<&RelPath> = only.iter().collect();
    paths.sort_unstable();
    paths.dedup();
    let found = pool::for_each(&paths, threads, |path| {
        ctx.check()?;
        match root.metadata(path) {
            Err(error) if error.kind() == ErrorKind::UnsafePath => Ok(Err(LINK)),
            found => found.map(Ok),
        }
    })?;
    let mut listing = Listing::default();
    let mut taken = HashSet::new();
    for (path, found) in paths.into_iter().zip(found) {
        let metadata = match found {
            Ok(Some(metadata)) => metadata,
            Ok(None) => continue,
            Err(reason) => {
                listing.unsupported(path.to_string(), reason);
                continue;
            }
        };
        if scope.is_excluded(path) {
            listing.ignored.push(path.to_string());
            listing.exclude(path.clone());
        } else if is_link(&metadata) {
            listing.unsupported(path.to_string(), LINK);
        } else if !metadata.is_file() {
            listing.unsupported(path.to_string(), SPECIAL);
        } else if !taken.insert(path.collision_key()) {
            listing.unsupported(path.to_string(), COLLISION);
        } else {
            let read_only = is_read_only(metadata.file_attributes());
            listing.files.push(Listed { path: path.clone(), size: metadata.len(), read_only });
        }
    }
    Ok(listing.finish())
}

#[cfg(test)]
mod tests {
    use udm_core::scope::TrackedScope;
    use udm_core::testkit::Tree;

    use super::*;

    #[test]
    fn a_survey_counts_what_a_scan_would_cover() {
        let dir = tempfile::tempdir().unwrap();
        let tree = Tree::new().file("a.bin", "12345").file("data/b.bin", "123").file("logs/x.log", "left out");
        tree.write_to(dir.path());
        let scope = |only: Option<&str>| {
            let only = only.map(|path| vec![RelPath::parse(path).unwrap()]);
            TrackedScope { only, exclude: vec!["logs".into()] }.compile().unwrap()
        };
        let all = survey(dir.path(), &scope(None), &OpContext::detached()).unwrap();
        assert_eq!((all.tracked_files, all.tracked_bytes, all.excluded_files), (2, 8, 1));
        assert_eq!(all.excluded_examples, [RelPath::parse("logs/x.log").unwrap()]);
        let one = survey(dir.path(), &scope(Some("data/b.bin")), &OpContext::detached()).unwrap();
        assert_eq!((one.tracked_files, one.tracked_bytes), (1, 3));
        assert!(survey(&dir.path().join("none"), &scope(None), &OpContext::detached()).is_err());
    }
}
