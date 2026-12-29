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
    let afresh = matches!(cause, Cause::Scanned { .. });
    let (event, claims, beside) = match cause {
        Cause::Scanned { claims } => (VersionEvent::Scanned, claims, Vec::new()),
        Cause::Installed { beside } => (VersionEvent::Installed, Vec::new(), beside),
    };
    // First, because it holds for both sides of a crash. Without it the folder
    // would only be shown as changed.
    if let Err(error) = notes::expect(engine, installation, item.installation.applied_build, applied, beside) {
        tracing::warn!(%error, "the user's own files of a folder are not remembered");
    }
    // Like the notes above, right on either side of a crash: it speaks about
    // one version.
    super::note_launcher(engine, &item, base, afresh);
    notes::set_differs(engine, installation, None);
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
/// enabled. What the add-ons brought or replaced never becomes part of it,
/// whatever its program has written over it since: it keeps the original, or
/// nothing. Everywhere else the folder counts.
pub(crate) fn base_from_scan(
    found: &Manifest,
    gave: &Manifest,
    previous_base: &Manifest,
    scope: &ScopeMatcher,
) -> Result<Manifest> {
    let hash = |file: Option<&FileEntry>| file.map(|f| f.hash);
    // A file that an add-on removed and that is there again counts as found.
    let counts = |path: &RelPath| {
        let brought = gave.file(path);
        brought.is_none() || hash(brought) == hash(previous_base.file(path))
    };
    let hidden = |original: &&FileEntry| match gave.file(&original.path) {
        Some(replaced) => replaced.hash != original.hash,
        // Removed by an add-on and still absent.
        None => found.file(&original.path).is_none(),
    };
    let originals = previous_base.files.iter().filter(|original| scope.is_tracked(&original.path) && hidden(original));
    with_files(found, found.files.iter().filter(|file| counts(&file.path)).chain(originals).cloned().collect())
}

/// What the add-ons still stand for in a folder that is recorded as it was
/// `found`: where its program has changed a file that they brought or replaced,
/// what they gave, so that switching them off knows that there is something to
/// lose, and switching them again leaves the program's file alone. A file that
/// is the original again, or gone, is simply no longer the add-on's.
pub(crate) fn still_given(found: &Manifest, gave: &Manifest, previous_base: &Manifest) -> Result<Manifest> {
    let hash = |file: Option<&FileEntry>| file.map(|f| f.hash);
    let files = found.files.iter().map(|file| {
        let original = hash(previous_base.file(&file.path));
        // Where an add-on removed a file, what is there now is nobody's but the folder's.
        let kept = gave.file(&file.path).filter(|brought| {
            Some(brought.hash) != original && Some(file.hash) != original && file.hash != brought.hash
        });
        kept.unwrap_or(file).clone()
    });
    with_files(found, files.collect())
}

/// `like` with these files instead of its own.
fn with_files(like: &Manifest, mut files: Vec<FileEntry>) -> Result<Manifest> {
    files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    // A folder that was empty may hold a file again.
    let occupied: HashSet<RelPath> = files.iter().flat_map(|file| file.path.ancestors()).collect();
    let empty_dirs = like.empty_dirs.iter().filter(|dir| !occupied.contains(*dir)).cloned().collect();
    Manifest::new(like.chunking, files, empty_dirs)
}
