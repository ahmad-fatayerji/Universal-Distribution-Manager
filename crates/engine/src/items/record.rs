//! Writing down what a folder now holds: after a scan found it, or after an
//! update put it there.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use udm_core::scope::ScopeMatcher;
use udm_core::{BuildId, ChunkingParams, CollectionId, FileEntry, Manifest, ProfileId, RelPath, Result, VersionClaim};
use udm_storage::VersionEvent;

use super::memory::OnDisk;
use super::{content_changed, find, notes};
use crate::differences::{Differences, widest};
use crate::{Inner, keeping, now_unix};

/// The facts about a folder, which change together.
pub(crate) struct NewState {
    /// The version, without add-ons.
    pub base: Arc<Manifest>,
    pub profile: Option<ProfileId>,
    /// What the files are: the base with the enabled add-ons.
    pub applied: Arc<Manifest>,
    /// The same without what their program has changed in files of theirs, see
    /// [`super::given`].
    pub given: Arc<Manifest>,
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
        let given = engine.db.put_manifest(&state.given)?;
        engine.db.record_version(id, base, event, now)?;
        for claim in claims {
            engine.db.record_claim(id, claim)?;
        }
        if event == VersionEvent::Scanned {
            engine.db.set_last_scan(installation, now)?;
        }
        engine.db.set_installed_state(installation, Some(base), state.profile, Some(applied), Some(given))?;
        in_batch()
    })?;
    {
        let mut manifests = engine.items.manifests.lock();
        manifests.put(base, item.installation.chunking, state.base.clone());
        manifests.put(applied, item.installation.chunking, state.applied.clone());
    }
    // The same version may have been noted as changed until now.
    notes::set_changed(engine, installation, applied, false);
    engine.items.with(id, |memory| {
        (memory.on_disk, memory.interrupted, memory.gone) = (Some(OnDisk::Installed), None, false);
    });
    content_changed(engine, id);
    keeping::copy::recorded(engine, id);
    Ok(base)
}

/// The version behind the add-ons that are on, in a folder that holds `found`. A
/// file that they brought, replaced or removed is the version's original there, or
/// nothing, unless what is there `counts`; it is asked with what the folder has
/// now and what the add-ons gave. Everywhere else the folder counts, and so does
/// a file that an add-on had removed and that is there again.
pub(crate) fn behind_add_ons(
    found: &Manifest,
    gave: &Manifest,
    previous_base: &Manifest,
    scope: &ScopeMatcher,
    counts: impl Fn(Option<&FileEntry>, &FileEntry) -> bool,
) -> Result<Manifest> {
    let theirs = Differences::between(previous_base, gave);
    let (touched, others): (Vec<&FileEntry>, Vec<&FileEntry>) =
        found.files.iter().partition(|file| theirs.contains(&file.path));
    let touched: HashMap<String, &FileEntry> =
        touched.into_iter().map(|file| (file.path.collision_key(), file)).collect();
    let behind = theirs.iter().filter_map(|(key, (original, brought))| {
        let now = touched.get(key).copied();
        let is_the_folders = match brought {
            Some(brought) => counts(now, brought),
            None => now.is_some(),
        };
        if is_the_folders { now } else { original.filter(|original| scope.is_tracked(&original.path)) }
    });
    let blocks = widest(&[found, previous_base]);
    with_files(found, blocks, others.into_iter().chain(behind).cloned().collect())
}

/// The base version of a folder that changed outside the app while add-ons were
/// enabled. What the add-ons brought or replaced never becomes part of it,
/// whatever its program has written over it since.
pub(crate) fn base_from_scan(
    found: &Manifest,
    gave: &Manifest,
    previous_base: &Manifest,
    scope: &ScopeMatcher,
) -> Result<Manifest> {
    behind_add_ons(found, gave, previous_base, scope, |_, _| false)
}

/// What the add-ons still stand for in a folder that is recorded as it was
/// `found`: where its program has changed a file that they brought or replaced,
/// what they gave, so that switching them off knows that there is something to
/// lose, and switching them again leaves the program's file alone. A file that
/// is the original again, or gone, is simply no longer the add-on's.
pub(crate) fn still_given(found: &Manifest, gave: &Manifest, previous_base: &Manifest) -> Result<Manifest> {
    let theirs = Differences::between(previous_base, gave);
    let files = found.files.iter().map(|file| match theirs.get(&file.path) {
        Some((original, Some(brought))) if original.is_none_or(|original| original.hash != file.hash) => {
            FileEntry { path: file.path.clone(), ..brought.clone() }
        }
        _ => file.clone(),
    });
    with_files(found, widest(&[found, gave]), files.collect())
}

/// `like` with these files instead of its own, cut into such `blocks`.
pub(super) fn with_files(like: &Manifest, blocks: ChunkingParams, files: Vec<FileEntry>) -> Result<Manifest> {
    // A folder that was empty may hold a file again.
    let occupied: HashSet<RelPath> = files.iter().flat_map(|file| file.path.ancestors()).collect();
    let empty_dirs = like.empty_dirs.iter().filter(|dir| !occupied.contains(*dir)).cloned().collect();
    Manifest::new(blocks, files, empty_dirs)
}
