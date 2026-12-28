//! Names as Windows sees them: two spellings that differ only in case are one
//! name, and a name is either a file or a folder.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hash, Hasher, RandomState};

use rayon::prelude::*;

use crate::path::collision_key;
use crate::{FileEntry, Manifest, RelPath};

/// Calls `visit` with every path and with every folder that contains one, each
/// exactly once. The paths must be sorted: all paths below a folder are then
/// neighbours, so a folder is new exactly when the previous path is not in it.
fn each_name<'a>(previous: Option<&str>, paths: impl Iterator<Item = &'a str>, mut visit: impl FnMut(&'a str, bool)) {
    let mut previous = previous.unwrap_or_default();
    for path in paths {
        let shared = path.bytes().zip(previous.bytes()).take_while(|(a, b)| a == b).count();
        for (at, _) in path[..].match_indices('/').skip_while(|(at, _)| *at < shared) {
            visit(&path[..at], true);
        }
        visit(path, false);
        previous = path;
    }
}

/// Whether no two entries, and no entry and folder, share a name. May say no
/// for names that are fine, with negligible probability, but never the reverse.
/// Both lists must be sorted.
pub(crate) fn all_distinct(files: &[FileEntry], empty_dirs: &[RelPath]) -> bool {
    const PART: usize = 8 * 1024;
    let paths = merged(files, empty_dirs);
    // Randomly keyed, so nobody can prepare names that seem to collide.
    let state = RandomState::new();
    let mut keys: Vec<u64> = paths
        .par_chunks(PART)
        .enumerate()
        .flat_map_iter(|(index, part)| {
            let previous = (index * PART).checked_sub(1).map(|at| paths[at]);
            let mut keys = Vec::with_capacity(part.len() + part.len() / 8);
            let mut lower = Vec::new();
            each_name(previous, part.iter().copied(), |name, _| {
                let mut hasher = state.build_hasher();
                if name.is_ascii() {
                    lower.clear();
                    lower.extend(name.bytes().map(|b| b.to_ascii_lowercase()));
                    lower.hash(&mut hasher);
                } else {
                    collision_key(name).into_bytes().hash(&mut hasher);
                }
                keys.push(hasher.finish());
            });
            keys
        })
        .collect();
    keys.par_sort_unstable();
    keys.par_windows(2).all(|pair| pair[0] != pair[1])
}

fn merged<'a>(files: &'a [FileEntry], dirs: &'a [RelPath]) -> Vec<&'a str> {
    let mut paths = Vec::with_capacity(files.len() + dirs.len());
    let mut dirs = dirs.iter().map(RelPath::as_str).peekable();
    for file in files {
        while let Some(dir) = dirs.next_if(|dir| *dir < file.path.as_str()) {
            paths.push(dir);
        }
        paths.push(file.path.as_str());
    }
    paths.extend(dirs);
    paths
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NameKind {
    File,
    /// Contains files.
    Folder,
    /// Contains no files, at any depth.
    EmptyFolder,
}

/// How a version spells the names that some other paths need.
pub(crate) struct Spelling<'a>(HashMap<String, (Cow<'a, str>, NameKind)>);

impl<'a> Spelling<'a> {
    /// Looks up `paths` and the folders they are in.
    pub fn of<'p>(base: &'a Manifest, paths: impl Iterator<Item = &'p RelPath>) -> Self {
        let mut wanted = HashSet::new();
        for path in paths {
            let key = path.collision_key();
            wanted.extend(key.match_indices('/').map(|(at, _)| key[..at].to_owned()));
            wanted.insert(key);
        }
        let mut found = HashMap::with_capacity(wanted.len());
        if !wanted.is_empty() {
            let mut look = |name: &'a str, kind| {
                if let Some(key) = wanted.take(&collision_key(name)) {
                    found.insert(key, (Cow::Borrowed(name), kind));
                }
            };
            each_name(None, base.files.iter().map(|f| f.path.as_str()), |name, is_folder| {
                look(name, if is_folder { NameKind::Folder } else { NameKind::File });
            });
            // What was not found above and shows up here holds no file.
            each_name(None, base.empty_dirs.iter().map(RelPath::as_str), |name, _| look(name, NameKind::EmptyFolder));
        }
        Self(found)
    }

    pub fn kind(&self, path: &str) -> Option<NameKind> {
        self.0.get(&collision_key(path)).map(|(_, kind)| *kind)
    }

    /// The same path with every part that is known spelled the known way.
    pub fn apply<'p>(&self, path: &'p RelPath) -> Cow<'p, RelPath> {
        let ends = path.as_str().match_indices('/').map(|(at, _)| at).rev();
        for end in std::iter::once(path.as_str().len()).chain(ends) {
            let (known, rest) = path.as_str().split_at(end);
            if let Some((spelled, _)) = self.0.get(&collision_key(known)) {
                return match RelPath::parse(&format!("{spelled}{rest}")) {
                    Ok(respelled) if respelled != *path => Cow::Owned(respelled),
                    // Unchanged, or too long that way: the names then clash,
                    // which is reported like any other clash.
                    _ => Cow::Borrowed(path),
                };
            }
        }
        Cow::Borrowed(path)
    }

    /// Makes later paths follow the spelling of this one.
    pub fn learn(&mut self, path: &RelPath) {
        for (at, _) in path.as_str().match_indices('/') {
            let folder = &path.as_str()[..at];
            self.0.entry(collision_key(folder)).or_insert_with(|| (Cow::Owned(folder.to_owned()), NameKind::Folder));
        }
        let own = (Cow::Owned(path.as_str().to_owned()), NameKind::File);
        self.0.entry(path.collision_key()).or_insert(own);
    }
}
