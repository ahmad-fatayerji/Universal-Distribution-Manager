//! Writing down what a folder now holds: after a scan found it, or after an
//! update put it there.

use std::collections::HashSet;
use std::sync::Arc;

use udm_core::scope::ScopeMatcher;
use udm_core::{BuildId, CollectionId, FileEntry, Manifest, ProfileId, RelPath, Result, VersionClaim};
use udm_storage::VersionEvent;

use super::memory::OnDisk;
use super::{content_changed, find, notes};
use crate::{Inner, keeping, now_unix};

/// The three facts about a folder, which change together.
pub(crate) struct NewState {
    /// The version, without add-ons.
    pub base: Arc<Manifest>,
    pub profile: Option<ProfileId>,
    /// What the files are: the base with the enabled add-ons.
    pub applied: Arc<Manifest>,
}

/// How the state came to be.
pub(crate) enum Cause {
    /// A scan found the folder like this.
    Scanned { claims: Vec<VersionClaim> },
    /// This app put the version there, in a transaction that has finished.
    Installed {
        /// The user's own files in the folder, see [`notes::beside`].
        beside: Vec<RelPath>,
    },
}

/// Records the new state in one database batch, together with whatever
/// `in_batch` changes; that must not use the chunk store. Call while holding
/// the folder, which a job does. Repeating it is harmless. Returns the base
/// build.
pub(crate) fn record_state(
    engine: &Inner,
    id: CollectionId,
    state: &NewState,
    cause: Cause,
    in_batch: impl FnOnce() -> Result<()>,
) -> Result<BuildId> {
    let item = find(engine, id)?;
    let installation = item.installation.id;
    let base = state.base.build_id();
    let applied = state.applied.build_id();
    let now = now_unix();
    let (event, claims, beside) = match cause {
        Cause::Scanned { claims } => (VersionEvent::Scanned, claims, Vec::new()),
        Cause::Installed { beside } => (VersionEvent::Installed, Vec::new(), beside),
    };
    // First, because it holds for both sides of a crash. Without it the folder
    // would only be shown as changed.
    if let Err(error) = notes::expect(engine, installation, item.installation.applied_build, applied, beside) {
        tracing::warn!(%error, "the user's own files of a folder are not remembered");
    }
    engine.db.batch(|| {
        engine.db.put_manifest(&state.base)?;
        engine.db.put_manifest(&state.applied)?;
        engine.db.record_version(id, base, event, now)?;
        for claim in claims {
            engine.db.record_claim(id, claim)?;
        }
        if event == VersionEvent::Scanned {
            engine.db.set_last_scan(installation, now)?;
        }
        engine.db.set_installed_state(installation, Some(base), state.profile, Some(applied))?;
        in_batch()
    })?;
    {
        let mut manifests = engine.items.manifests.lock();
        manifests.put(base, item.installation.chunking, state.base.clone());
        manifests.put(applied, item.installation.chunking, state.applied.clone());
    }
    engine.items.with(id, |memory| {
        (memory.on_disk, memory.interrupted, memory.gone) = (Some(OnDisk::Installed), None, false);
    });
    content_changed(engine, id);
    keeping::copy::recorded(engine, id);
    Ok(base)
}

/// The base version of a folder that changed outside the app while add-ons were
/// enabled: a file that still is what was applied keeps the content it has
/// without the add-ons, everywhere else the folder counts.
pub(crate) fn base_from_scan(
    found: &Manifest,
    applied: &Manifest,
    previous_base: &Manifest,
    scope: &ScopeMatcher,
) -> Result<Manifest> {
    let same = |a: Option<&FileEntry>, b: Option<&FileEntry>| a.map(|f| f.hash) == b.map(|f| f.hash);
    let mut files = Vec::with_capacity(found.files.len());
    for file in &found.files {
        let installed = applied.file(&file.path);
        let original = previous_base.file(&file.path);
        if same(Some(file), installed) && !same(installed, original) {
            // Replaced or added by an add-on; an added one has no original.
            files.extend(original.cloned());
        } else {
            files.push(file.clone());
        }
    }
    // Removed by an add-on and still absent.
    let removed = previous_base.files.iter().filter(|original| {
        scope.is_tracked(&original.path)
            && applied.file(&original.path).is_none()
            && found.file(&original.path).is_none()
    });
    files.extend(removed.cloned());
    // A folder that was empty may hold an original again.
    let occupied: HashSet<RelPath> = files.iter().flat_map(|file| file.path.ancestors()).collect();
    let empty_dirs = found.empty_dirs.iter().filter(|dir| !occupied.contains(*dir)).cloned().collect();
    Manifest::new(found.chunking, files, empty_dirs)
}
