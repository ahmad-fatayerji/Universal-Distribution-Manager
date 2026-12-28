//! Packages: independently stored sets of file changes that can be switched on
//! and off on top of a base version.
//!
//! A profile is an ordered list of packages. Composing them with the installed
//! base version gives an ordinary [`Manifest`], so enabling, disabling and
//! switching are normal updates with the normal preview, transaction and
//! recovery. A package refers to its base only through the original files it
//! replaces, which is why it survives updates of the base: afterwards it is
//! checked again and either still fits or is reported, never forced.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{BuildId, ContentHash, Error, ErrorKind, FileEntry, Manifest, PackageId, RelPath, Result};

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
    pub chunking: crate::ChunkingParams,
    /// Base versions it was made for or confirmed to work with. Informational:
    /// what decides is whether the original files still match.
    pub made_for: Vec<BuildId>,
    /// Sorted by path, one change per path.
    pub changes: Vec<PackageChange>,
}

impl Package {
    /// Captures what turns `base` into `modified`. Both manifests must have been
    /// restricted to the files the user chose to include.
    pub fn from_difference(name: String, base: &Manifest, modified: &Manifest) -> Result<Self> {
        let mut changes = Vec::new();
        for entry in &modified.files {
            match base.file(&entry.path) {
                None => changes.push(PackageChange::Add(entry.clone())),
                Some(old) if old.hash != entry.hash => {
                    changes.push(PackageChange::Replace { entry: entry.clone(), original: old.hash })
                }
                Some(_) => {}
            }
        }
        for old in base.files.iter().filter(|f| modified.file(&f.path).is_none()) {
            changes.push(PackageChange::Remove { path: old.path.clone(), original: old.hash });
        }
        Self::with_changes(name, base, modified.chunking, changes)
    }

    /// Treats every file of `files` as an addition or replacement, the way most
    /// modifications are distributed: a folder to be laid over the original.
    pub fn from_overlay(name: String, base: &Manifest, files: &Manifest) -> Result<Self> {
        let change = |entry: &FileEntry| match base.file(&entry.path) {
            Some(old) if old.hash == entry.hash => None,
            Some(old) => Some(PackageChange::Replace { entry: entry.clone(), original: old.hash }),
            None => Some(PackageChange::Add(entry.clone())),
        };
        Self::with_changes(name, base, files.chunking, files.files.iter().filter_map(change).collect())
    }

    fn with_changes(
        name: String,
        base: &Manifest,
        chunking: crate::ChunkingParams,
        mut changes: Vec<PackageChange>,
    ) -> Result<Self> {
        changes.sort_by(|a, b| a.path().cmp(b.path()));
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
        let mut issues = Vec::new();
        for change in &self.changes {
            let path = change.path();
            let kind = match (change, base.file(path)) {
                _ if is_protected_component(path) => Some(IssueKind::ProtectedComponent),
                (PackageChange::Add(entry), Some(now)) if now.hash != entry.hash => Some(IssueKind::NowInBase),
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
            issues.extend(kind.map(|kind| PackageIssue { path: path.clone(), kind }));
        }
        issues
    }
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
/// [`compatible`] first to leave those out and report them.
pub fn compose(base: &Manifest, packages: &[&Package]) -> Result<Composition> {
    let mut files: BTreeMap<RelPath, FileEntry> = base.files.iter().map(|f| (f.path.clone(), f.clone())).collect();
    let mut changed_by: HashMap<RelPath, (&Package, Option<ContentHash>)> = HashMap::new();
    let mut overlaps = Vec::new();
    for package in packages {
        if package.chunking != base.chunking {
            return Err(Error::new(ErrorKind::Unsupported, format!("{} must be imported again", package.name)));
        }
        if let Some(issue) = package.issues(base).first() {
            let kind = match issue.kind {
                IssueKind::ProtectedComponent => ErrorKind::ProtectedComponent,
                _ => ErrorKind::IncompatibleBase,
            };
            return Err(Error::new(kind, format!("{} does not fit this version: {}", package.name, issue.path)));
        }
        for change in &package.changes {
            let path = change.path();
            let result = change.entry().map(|e| e.hash);
            if let Some((earlier, was)) = changed_by.insert(path.clone(), (package, result))
                && was != result
            {
                overlaps.push(Overlap { path: path.clone(), loser: earlier.id, winner: package.id });
            }
            match change.entry() {
                Some(entry) => files.insert(path.clone(), entry.clone()),
                None => files.remove(path),
            };
        }
    }
    // A folder is only listed as empty if no package put a file in or at it.
    let occupied: HashSet<RelPath> = files.keys().flat_map(|f| f.ancestors().chain([f.clone()])).collect();
    let empty_dirs = base.empty_dirs.iter().filter(|dir| !occupied.contains(*dir)).cloned().collect();
    let manifest = Manifest::new(base.chunking, files.into_values().collect(), empty_dirs)?;
    Ok(Composition { manifest, overlaps })
}

/// Splits packages into those that fit the base and those that do not. Used
/// after the base was updated: the former stay enabled, the latter are switched
/// off, kept in storage and reported.
pub fn compatible<'a>(
    base: &Manifest,
    packages: &[&'a Package],
) -> (Vec<&'a Package>, Vec<(&'a Package, Vec<PackageIssue>)>) {
    let (mut fit, mut unfit) = (Vec::new(), Vec::new());
    for package in packages {
        let issues = package.issues(base);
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
