//! What has to be known about a folder at the next start and is not in the
//! database: whether it differed from the installed version when it was last
//! compared and how, which files beside that version are the user's own, and which
//! build the launcher had when the version was recorded.
//!
//! Files of the user's own that lay in the folder when a version was installed
//! are not a change of that version. Each folder has one small file. It is
//! written *before* the database changes and speaks about builds, not about
//! "now", so that it is right whether or not a crash stops the change.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use udm_core::{BuildId, InstallationId, Manifest, RelPath, Result};

use crate::{Inner, files};

/// More own files than this are not remembered; the folder then counts as
/// changed.
const MAX_OWN_FILES: usize = 100_000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Notes {
    /// The folder differed from this applied build.
    changed: Option<BuildId>,
    /// For the installed version and, while an update is being recorded, also
    /// for the next one.
    beside: Vec<Beside>,
    /// What the last comparison found different from this applied build.
    differs: Option<(BuildId, Changes)>,
    /// The launcher's build number when this base version was recorded.
    launcher: Option<(BuildId, u64)>,
}

/// Files that are not as recorded.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Changes {
    pub files: u64,
    pub bytes: u64,
    pub examples: Vec<RelPath>,
    /// Patterns that would leave out what the program writes for itself.
    pub leave_out: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Beside {
    applied: BuildId,
    files: Vec<RelPath>,
}

fn path(engine: &Inner, installation: InstallationId) -> PathBuf {
    engine.config.notes_dir().join(format!("{installation}.json"))
}

/// A missing or damaged file means that nothing is known, which only shows more
/// folders as changed.
fn read(engine: &Inner, installation: InstallationId) -> Notes {
    files::read_json(&path(engine, installation), MAX_BYTES).unwrap_or_default()
}

fn write(engine: &Inner, installation: InstallationId, notes: &Notes) -> Result<()> {
    files::write_json(&path(engine, installation), notes)
}

/// Notes which files will be the user's own once `next` is recorded as applied,
/// keeping what is known about the current version. Call before that.
pub(super) fn expect(
    engine: &Inner,
    installation: InstallationId,
    current: Option<BuildId>,
    next: BuildId,
    own_files: Vec<RelPath>,
) -> Result<()> {
    let mut notes = read(engine, installation);
    if own_files.is_empty() && !notes.beside.iter().any(|beside| beside.applied == next) {
        return Ok(());
    }
    notes.beside.retain(|beside| Some(beside.applied) == current && beside.applied != next);
    let mut files = own_files;
    files.truncate(MAX_OWN_FILES);
    notes.beside.push(Beside { applied: next, files });
    write(engine, installation, &notes)
}

/// The user's own files beside this applied build.
pub(crate) fn own_files(engine: &Inner, installation: InstallationId, applied: BuildId) -> HashSet<RelPath> {
    let notes = read(engine, installation);
    notes
        .beside
        .into_iter()
        .find(|beside| beside.applied == applied)
        .map_or_else(HashSet::new, |beside| beside.files.into_iter().collect())
}

/// What the last comparison with `applied` found different.
pub(super) fn differs(engine: &Inner, installation: InstallationId, applied: BuildId) -> Option<Changes> {
    read(engine, installation).differs.filter(|(build, _)| *build == applied).map(|(_, changes)| changes)
}

pub(super) fn set_differs(engine: &Inner, installation: InstallationId, differs: Option<(BuildId, Changes)>) {
    let mut notes = read(engine, installation);
    if notes.differs == differs {
        return;
    }
    notes.differs = differs;
    if let Err(error) = write(engine, installation, &notes) {
        tracing::warn!(%error, "what differs in a folder is not remembered");
    }
}

pub(super) fn launcher(engine: &Inner, installation: InstallationId, base: BuildId) -> Option<u64> {
    read(engine, installation).launcher.filter(|(build, _)| *build == base).map(|(_, number)| number)
}

/// Notes the launcher's build for `base`. Unless it is to be `afresh`, what is
/// known about that version stays: other add-ons do not record it anew.
pub(super) fn set_launcher(engine: &Inner, installation: InstallationId, base: BuildId, number: u64, afresh: bool) {
    let mut notes = read(engine, installation);
    let known = notes.launcher.filter(|(build, _)| *build == base);
    if known.is_some_and(|(_, was)| !afresh || was == number) {
        return;
    }
    notes.launcher = Some((base, number));
    if let Err(error) = write(engine, installation, &notes) {
        tracing::warn!(%error, "the launcher's build of a folder is not remembered");
    }
}

/// Whether the folder differed from `applied` when it was last compared.
pub(super) fn was_changed(engine: &Inner, installation: InstallationId, applied: BuildId) -> bool {
    read(engine, installation).changed == Some(applied)
}

/// Remembers the result of a comparison with `applied`.
pub(super) fn set_changed(engine: &Inner, installation: InstallationId, applied: BuildId, changed: bool) {
    let mut notes = read(engine, installation);
    let changed = changed.then_some(applied);
    if notes.changed == changed {
        return;
    }
    notes.changed = changed;
    if let Err(error) = write(engine, installation, &notes) {
        tracing::warn!(%error, "whether a folder changed is not remembered");
    }
}

pub(super) fn forget(engine: &Inner, installation: InstallationId) {
    // Usually there are none.
    let _ = fs::remove_file(path(engine, installation));
}

/// The user's own files beside a version that is about to be, or was just, put
/// into the folder: everything `found` before the update that neither the
/// version `installed` until then nor the new one has, and the copies the
/// update made of files the user had changed.
pub(crate) fn beside(
    found: &Manifest,
    installed: Option<&Manifest>,
    applied: &Manifest,
    kept_copies: &[RelPath],
) -> Vec<RelPath> {
    let known: HashSet<String> = installed
        .into_iter()
        .chain([applied])
        .flat_map(|manifest| &manifest.files)
        .map(|file| file.path.collision_key())
        .collect();
    let paths = found.files.iter().map(|file| &file.path).filter(|path| !known.contains(&path.collision_key()));
    paths.chain(kept_copies).cloned().collect()
}
