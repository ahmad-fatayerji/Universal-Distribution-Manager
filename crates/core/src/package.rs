//! Packages: independently stored sets of file changes that can be switched on
//! and off on top of a base version.
//!
//! A profile is an ordered list of packages. Composing them with the installed
//! base version gives an ordinary [`Manifest`], so enabling, disabling and
//! switching are normal updates with the normal preview, transaction and
//! recovery. A package refers to its base only through the original files it
//! replaces, which is why it survives updates of the base: afterwards it is
//! checked again and either still fits or is reported, never forced.
//!
//! Names are matched the way Windows matches them. Modifications are often
//! packed as `Data/Mods` for a folder that is called `data/mods`; the spelling
//! of the base version always wins.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read};

use serde::{Deserialize, Serialize};

use crate::codec::at_most;
use crate::limits::MAX_FILES;
use crate::names::{NameKind, Spelling};
use crate::{
    BlobRef, BlobSink, BlobSource, BuildId, ChunkRef, ChunkingParams, ContentHash, Error, ErrorKind, FileEntry, Hasher,
    Manifest, OpContext, PackageId, RelPath, Result, chunk_reader,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackageChange {
    Add(FileEntry),
    /// `original` is the content this file was made to replace.
    Replace {
        entry: FileEntry,
        original: ContentHash,
    },
    Remove {
        path: RelPath,
        original: ContentHash,
    },
}

impl PackageChange {
    pub fn path(&self) -> &RelPath {
        match self {
            Self::Add(entry) | Self::Replace { entry, .. } => &entry.path,
            Self::Remove { path, .. } => path,
        }
    }

    pub fn entry(&self) -> Option<&FileEntry> {
        match self {
            Self::Add(entry) | Self::Replace { entry, .. } => Some(entry),
            Self::Remove { .. } => None,
        }
    }
}

/// The file content lives in the chunk store, not here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Package {
    pub id: PackageId,
    pub name: String,
    pub version: Option<String>,
    pub notes: String,
    pub chunking: ChunkingParams,
    /// Base versions it was made for or confirmed to work with. Informational:
    /// what decides is whether the original files still match.
    pub made_for: Vec<BuildId>,
    /// Sorted by path, one change per path.
    #[serde(deserialize_with = "at_most::<MAX_FILES, _, _>")]
    pub changes: Vec<PackageChange>,
}

impl Package {
    /// Captures what turns `base` into `modified`. Both manifests must have been
    /// restricted to the files the user chose to include.
    pub fn from_difference(name: String, base: &Manifest, modified: &Manifest) -> Result<Self> {
        Self::from_changes(name, base, modified.chunking, Self::difference(base, modified))
    }

    /// Treats every file of `files` as an addition or replacement, the way most
    /// modifications are distributed: a folder to be laid over the original.
    pub fn from_overlay(name: String, base: &Manifest, files: &Manifest) -> Result<Self> {
        Self::from_changes(name, base, files.chunking, Self::overlay(base, files))
    }

    /// What turns `base` into `modified`, sorted by path; empty if nothing does.
    pub fn difference(base: &Manifest, modified: &Manifest) -> Vec<PackageChange> {
        let spelling = Spelling::of(base, modified.files.iter().map(|f| &f.path));
        let mut changes = Vec::new();
        let mut kept = HashSet::with_capacity(modified.files.len());
        for entry in &modified.files {
            let path = spelling.apply(&entry.path);
            changes.extend(change_to(base, entry, &path));
            kept.insert(path);
        }
        for old in base.files.iter().filter(|f| !kept.contains(&f.path)) {
            changes.push(PackageChange::Remove { path: old.path.clone(), original: old.hash });
        }
        changes.sort_by(|a, b| a.path().cmp(b.path()));
        changes
    }

    /// What laying `files` over `base` changes, sorted by path.
    pub fn overlay(base: &Manifest, files: &Manifest) -> Vec<PackageChange> {
        let spelling = Spelling::of(base, files.files.iter().map(|f| &f.path));
        let change = |entry: &FileEntry| change_to(base, entry, &spelling.apply(&entry.path));
        let mut changes: Vec<_> = files.files.iter().filter_map(change).collect();
        changes.sort_by(|a, b| a.path().cmp(b.path()));
        changes
    }

    /// A new package of these changes to `base`, sorted by path.
    pub fn from_changes(
        name: String,
        base: &Manifest,
        chunking: ChunkingParams,
        changes: Vec<PackageChange>,
    ) -> Result<Self> {
        let package = Self {
            id: PackageId::new(),
            name,
            version: None,
            notes: String::new(),
            chunking,
            made_for: vec![base.build_id()],
            changes,
        };
        package.validate()?;
        Ok(package)
    }

    /// Must be called on packages from outside the process.
    pub fn validate(&self) -> Result<()> {
        if self.changes.is_empty() {
            return Err(Error::malformed("the package contains no changes"));
        }
        if !self.changes.is_sorted_by(|a, b| a.path() < b.path()) {
            return Err(Error::malformed("package entries are not in canonical order"));
        }
        if self.name.trim().is_empty() || self.name.chars().count() > crate::version::MAX_NAME_CHARS {
            return Err(Error::malformed("the package has no usable name"));
        }
        // The manifest rules cover names, sizes, chunks and collisions.
        let files = self.changes.iter().filter_map(PackageChange::entry).cloned().collect();
        Manifest::new(self.chunking, files, Vec::new()).map(|_| ())
    }

    /// Files of licensing, anti-cheat or platform protection that the package
    /// would touch. Such a package can be looked at but never enabled.
    pub fn protected_paths(&self) -> Vec<RelPath> {
        self.changes.iter().map(PackageChange::path).filter(|p| is_protected_component(p)).cloned().collect()
    }

    /// Why the package does not fit this base. Empty means it fits.
    pub fn issues(&self, base: &Manifest) -> Vec<PackageIssue> {
        self.issues_with(base, &Spelling::of(base, self.changes.iter().map(PackageChange::path)))
    }

    fn issues_with(&self, base: &Manifest, spelling: &Spelling) -> Vec<PackageIssue> {
        let removed: HashSet<Cow<RelPath>> = self
            .changes
            .iter()
            .filter(|change| change.entry().is_none())
            .map(|change| spelling.apply(change.path()))
            .collect();
        let mut issues = Vec::new();
        for change in &self.changes {
            let path = spelling.apply(change.path());
            let kind = match (change, base.file(&path)) {
                _ if is_protected_component(&path) => Some(IssueKind::ProtectedComponent),
                (PackageChange::Add(entry), Some(now)) if now.hash != entry.hash => Some(IssueKind::NowInBase),
                (PackageChange::Add(_), None) if name_is_taken(base, spelling, &path, &removed) => {
                    Some(IssueKind::NameTaken)
                }
                (PackageChange::Replace { entry, original }, Some(now))
                    if now.hash != *original && now.hash != entry.hash =>
                {
                    Some(IssueKind::OriginalChanged)
                }
                (PackageChange::Remove { original, .. }, Some(now)) if now.hash != *original => {
                    Some(IssueKind::OriginalChanged)
                }
                (PackageChange::Replace { .. }, None) => Some(IssueKind::OriginalMissing),
                _ => None,
            };
            issues.extend(kind.map(|kind| PackageIssue { path: path.into_owned(), kind }));
        }
        issues
    }

    /// The same package cut into chunks another way, for a base version that
    /// was. Reads the files from `blobs` and stores the new chunks in `out`.
    pub fn rechunked(
        &self,
        chunking: ChunkingParams,
        blobs: &dyn BlobSource,
        out: &dyn BlobSink,
        ctx: &OpContext,
    ) -> Result<Self> {
        chunking.validate()?;
        let mut package = Self { chunking, ..self.clone() };
        for change in &mut package.changes {
            if let PackageChange::Add(entry) | PackageChange::Replace { entry, .. } = change {
                let mut content = Content { chunks: entry.chunks.iter(), blobs, current: Vec::new(), read: 0 };
                let (mut chunks, mut hasher) = (Vec::new(), Hasher::new());
                let unreadable = |error: io::Error| match error.downcast::<Error>() {
                    Ok(original) => original,
                    Err(error) => Error::io("could not read", entry.path.as_str())(error),
                };
                chunk_reader(&mut content, chunking, unreadable, |chunk, bytes| {
                    ctx.check()?;
                    hasher.update(bytes);
                    out.put(&BlobRef { hash: chunk.hash, len: chunk.len }, bytes)?;
                    chunks.push(chunk);
                    Ok(())
                })?;
                let actual = hasher.finish();
                if actual != entry.hash {
                    return Err(Error::HashMismatch { what: entry.path.to_string(), expected: entry.hash, actual });
                }
                entry.chunks = chunks;
            }
        }
        Ok(package)
    }
}

/// The bytes of a stored file, one chunk in memory at a time.
struct Content<'a> {
    chunks: std::slice::Iter<'a, ChunkRef>,
    blobs: &'a dyn BlobSource,
    current: Vec<u8>,
    read: usize,
}

impl Read for Content<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        while self.read == self.current.len() {
            let Some(chunk) = self.chunks.next() else { return Ok(0) };
            self.current = self.blobs.read(&BlobRef { hash: chunk.hash, len: chunk.len }).map_err(io::Error::other)?;
            self.read = 0;
        }
        let read = (&self.current[self.read..]).read(into)?;
        self.read += read;
        Ok(read)
    }
}

/// What makes `path` of the base have the content of `entry`.
fn change_to(base: &Manifest, entry: &FileEntry, path: &RelPath) -> Option<PackageChange> {
    let entry = || FileEntry { path: path.clone(), ..entry.clone() };
    match base.file(path) {
        None => Some(PackageChange::Add(entry())),
        Some(old) => {
            let entry = entry();
            (old.hash != entry.hash).then_some(PackageChange::Replace { entry, original: old.hash })
        }
    }
}

/// Whether a new file at `path` would need a name that the base uses for a
/// folder, or a folder whose name the base uses for a file. Files that the
/// package itself removes are not in the way.
fn name_is_taken(base: &Manifest, spelling: &Spelling, path: &RelPath, removed: &HashSet<Cow<RelPath>>) -> bool {
    let stays = |file: &RelPath| !removed.contains(file);
    let folder_here = spelling.kind(path.as_str()) == Some(NameKind::Folder) && {
        let inside = format!("{path}/");
        let first = base.files.partition_point(|f| f.path.as_str() < inside.as_str());
        base.files[first..].iter().take_while(|f| f.path.as_str().starts_with(&inside)).any(|f| stays(&f.path))
    };
    folder_here
        || path
            .ancestors()
            .any(|dir| spelling.kind(dir.as_str()) == Some(NameKind::File) && stays(&spelling.apply(&dir)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageIssue {
    pub path: RelPath,
    pub kind: IssueKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssueKind {
    /// The base file it replaces or removes is different now, so the package
    /// was made for something else and could undo an update.
    OriginalChanged,
    /// The base file it replaces no longer exists.
    OriginalMissing,
    /// The base now has its own, different file at a path the package adds.
    NowInBase,
    /// The package adds a file where the base has a folder, or needs a folder
    /// where the base has a file.
    NameTaken,
    ProtectedComponent,
}

/// Two enabled packages that change the same file differently.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap {
    pub path: RelPath,
    pub loser: PackageId,
    /// Comes later in the profile, so its file is used.
    pub winner: PackageId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composition {
    /// Base plus packages: the target for an ordinary update.
    pub manifest: Manifest,
    pub overlaps: Vec<Overlap>,
}

/// Lays packages over a base in order; later ones win. Refuses packages that do
/// not fit, so that nothing incompatible is ever enabled by accident. Use
/// [`compatible`] first to leave those out and report them, and
/// [`Package::rechunked`] for those that were cut differently from the base.
pub fn compose(base: &Manifest, packages: &[&Package]) -> Result<Composition> {
    let mut spelling = Spelling::of(base, paths_of(packages));
    // Checked before `spelling` learns the names that packages bring along.
    for package in packages {
        if package.chunking != base.chunking {
            return Err(Error::new(ErrorKind::Unsupported, format!("{} uses another block size", package.name)));
        }
        if let Some(issue) = package.issues_with(base, &spelling).first() {
            let kind = match issue.kind {
                IssueKind::ProtectedComponent => ErrorKind::ProtectedComponent,
                _ => ErrorKind::IncompatibleBase,
            };
            return Err(Error::new(kind, format!("{} does not fit this version: {}", package.name, issue.path)));
        }
    }

    let mut files: BTreeMap<&RelPath, Cow<FileEntry>> =
        base.files.iter().map(|f| (&f.path, Cow::Borrowed(f))).collect();
    let mut changes = Vec::with_capacity(packages.iter().map(|p| p.changes.len()).sum());
    for package in packages {
        for change in &package.changes {
            let path = spelling.apply(change.path()).into_owned();
            if change.entry().is_some() {
                spelling.learn(&path);
            }
            changes.push((package.id, path, change.entry()));
        }
    }
    let mut changed_by: HashMap<&RelPath, (PackageId, Option<ContentHash>)> = HashMap::with_capacity(changes.len());
    let mut overlaps = Vec::new();
    for (package, path, entry) in &changes {
        let result = entry.map(|e| e.hash);
        if let Some((earlier, was)) = changed_by.insert(path, (*package, result))
            && was != result
        {
            overlaps.push(Overlap { path: path.clone(), loser: earlier, winner: *package });
        }
        match entry {
            Some(entry) => {
                let entry = FileEntry { path: path.clone(), ..(*entry).clone() };
                files.insert(path, Cow::Owned(entry))
            }
            None => files.remove(path),
        };
    }
    // A folder is only listed as empty if no package put a file in or at it.
    let occupied: HashSet<RelPath> = changed_by.keys().flat_map(|f| f.ancestors().chain([(*f).clone()])).collect();
    let empty_dirs = base.empty_dirs.iter().filter(|dir| !occupied.contains(*dir)).cloned().collect();
    let files = files.into_values().map(Cow::into_owned).collect();
    // Each package fits the base, so what remains are packages that need the
    // same name for a file and a folder.
    let manifest = Manifest::new(base.chunking, files, empty_dirs)
        .map_err(|e| Error::new(ErrorKind::IncompatibleBase, format!("the add-ons cannot be combined: {e}")))?;
    Ok(Composition { manifest, overlaps })
}

fn paths_of<'a>(packages: &'a [&'a Package]) -> impl Iterator<Item = &'a RelPath> {
    packages.iter().flat_map(|package| package.changes.iter().map(PackageChange::path))
}

/// Splits packages into those that fit the base and those that do not. Used
/// after the base was updated: the former stay enabled, the latter are switched
/// off, kept in storage and reported.
pub fn compatible<'a>(
    base: &Manifest,
    packages: &[&'a Package],
) -> (Vec<&'a Package>, Vec<(&'a Package, Vec<PackageIssue>)>) {
    let spelling = Spelling::of(base, paths_of(packages));
    let (mut fit, mut unfit) = (Vec::new(), Vec::new());
    for package in packages {
        let issues = package.issues_with(base, &spelling);
        if issues.is_empty() { fit.push(*package) } else { unfit.push((*package, issues)) }
    }
    (fit, unfit)
}

/// Well-known files of licensing, anti-cheat and platform protection, plus
/// kernel drivers. A name list cannot be complete; it exists so that the app is
/// never the tool that swaps these out.
pub fn is_protected_component(path: &RelPath) -> bool {
    const FILES: [&str; 14] = [
        "steam_api.dll",
        "steam_api64.dll",
        "steamclient.dll",
        "steamclient64.dll",
        "steam_appid.txt",
        "eossdk-win64-shipping.dll",
        "eossdk-win32-shipping.dll",
        "galaxy.dll",
        "galaxy64.dll",
        "uplay_r1_loader.dll",
        "uplay_r1_loader64.dll",
        "upc_r2_loader64.dll",
        "sldl_dll.dll",
        "sppc.dll",
    ];
    const FOLDERS: [&str; 6] =
        ["easyanticheat", "easyanticheat_eos", "battleye", "punkbuster", "vanguard", "_commonredist"];
    let name = path.file_name().to_lowercase();
    FILES.contains(&name.as_str())
        || name.ends_with(".sys")
        || ["easyanticheat", "beclient", "beservice", "denuvo"].iter().any(|prefix| name.starts_with(prefix))
        || path.ancestors().any(|dir| FOLDERS.contains(&dir.file_name().to_lowercase().as_str()))
}
