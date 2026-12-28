//! What it takes to get from what a folder holds to another version. For large
//! folders that takes a moment, so lists wait for it only briefly; the rest is
//! worked out in the background, once, and remembered until the folder or the
//! chunk store changes.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use udm_api::Event;
use udm_core::{BlobRef, BuildId, ChunkingParams, CollectionId, ContentHash, Manifest, Result};
use udm_storage::{ChunkStore, chunk_set};
use udm_transactions::managed_base;

use crate::items::{self, ItemRecord, OnDisk, observe};
use crate::jobs::Task;
use crate::{Inner, versions};

/// How long a list waits for sizes that are not known yet.
const MOMENT: Duration = Duration::from_millis(100);
/// Folders with more blocks than this are left to the background at once.
const QUICK_BLOCKS: u64 = 300_000;
/// Background work lets others go first after this long.
const SLICE: Duration = Duration::from_secs(2);

/// A folder with nothing in it: the start for an item that is not here.
static NOTHING: LazyLock<Arc<Manifest>> = LazyLock::new(|| {
    Arc::new(Manifest { chunking: ChunkingParams::DEFAULT, files: Vec::new(), empty_dirs: Vec::new() })
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Measured {
    /// Neither in the folder nor in the store.
    pub download_bytes: u64,
    /// Everything is in the folder or in the store.
    pub complete: bool,
}

#[derive(Default)]
pub(crate) struct State(Mutex<Results>);

#[derive(Default)]
struct Results {
    /// Counts the changes that make results outdated, so that one that was
    /// being worked out at the time is not remembered.
    generation: u64,
    items: HashMap<CollectionId, OfItem>,
}

struct OfItem {
    /// What the folder held.
    from: BuildId,
    /// `None` where the file list is not known.
    targets: HashMap<BuildId, Option<Measured>>,
}

impl State {
    /// The chunk store changed.
    pub(crate) fn forget(&self) {
        let mut results = self.0.lock();
        *results = Results { generation: results.generation + 1, items: HashMap::new() };
    }

    /// A file list of this item arrived, or the item is gone.
    pub(crate) fn forget_item(&self, id: CollectionId) {
        let mut results = self.0.lock();
        results.generation += 1;
        results.items.remove(&id);
    }

    fn get(&self, id: CollectionId, from: BuildId, target: BuildId) -> Option<Option<Measured>> {
        let results = self.0.lock();
        results.items.get(&id).filter(|item| item.from == from)?.targets.get(&target).copied()
    }

    fn put(&self, id: CollectionId, from: BuildId, target: BuildId, result: Option<Measured>, generation: u64) {
        let mut results = self.0.lock();
        if results.generation != generation {
            return;
        }
        let item = results.items.entry(id).or_insert_with(|| OfItem { from, targets: HashMap::new() });
        if item.from != from {
            *item = OfItem { from, targets: HashMap::new() };
        }
        item.targets.insert(target, result);
    }
}

/// What the folder of an item holds now; without a folder, nothing. `None` when
/// it is known to have changed but not yet into what.
pub(crate) fn folder_content(engine: &Inner, item: Option<&ItemRecord>) -> Option<BuildId> {
    let present = item.filter(|item| item.is_present());
    let Some((item, applied)) = present.and_then(|item| Some((item, item.installation.applied_build?))) else {
        return Some(NOTHING.build_id());
    };
    match observe::on_disk(engine, item) {
        OnDisk::Installed => Some(applied),
        OnDisk::Changed(found) => found,
    }
}

/// What is known without waiting.
pub(super) enum Known {
    Measured(Measured),
    /// Its file list is not on this device.
    NoFileList,
    /// Being worked out in the background, which ends with
    /// [`Event::ItemChanged`].
    NotYet,
}

impl Known {
    pub(super) fn download_bytes(&self) -> Option<u64> {
        match self {
            Known::Measured(measured) => Some(measured.download_bytes),
            Known::NoFileList | Known::NotYet => None,
        }
    }
}

pub(super) fn known(engine: &Inner, id: CollectionId, from: Option<BuildId>, target: BuildId) -> Known {
    match from.and_then(|from| engine.versions.get(id, from, target)) {
        Some(Some(measured)) => Known::Measured(measured),
        Some(None) => Known::NoFileList,
        None => {
            engine.jobs.background.submit(Task::Measure(id));
            Known::NotYet
        }
    }
}

/// Works out as many of the `targets` as a list can wait for, in their order,
/// and leaves the others to the background.
pub(super) fn measure_briefly(engine: &Inner, id: CollectionId, item: Option<&ItemRecord>, targets: &[BuildId]) {
    let Some(from) = folder_content(engine, item) else {
        engine.jobs.background.submit(Task::Measure(id));
        return;
    };
    if targets.iter().all(|target| engine.versions.get(id, from, *target).is_some()) {
        return;
    }
    let until = Instant::now() + MOMENT;
    let done = is_quick(engine, item, from)
        && start_list(engine, item, from).is_ok_and(|start| {
            start.is_some_and(|start| {
                let done = work(engine, id, item, &start, targets, || Instant::now() < until);
                done.is_ok_and(|done| done.all)
            })
        });
    if !done {
        engine.jobs.background.submit(Task::Measure(id));
    }
}

fn is_quick(engine: &Inner, item: Option<&ItemRecord>, from: BuildId) -> bool {
    let Some(item) = item else { return true };
    let size = engine.db.build_totals(from).ok().flatten().map_or(0, |(size, _)| size);
    size / u64::from(item.installation.chunking.avg.max(1)) <= QUICK_BLOCKS
}

/// The file list of what the folder holds, if it is known without reading the
/// folder.
fn start_list(engine: &Inner, item: Option<&ItemRecord>, from: BuildId) -> Result<Option<Arc<Manifest>>> {
    match item {
        Some(item) if item.installation.applied_build == Some(from) => items::applied(engine, item),
        Some(item) if from != NOTHING.build_id() => Ok(items::scanned(engine, item, from)),
        _ => Ok(Some(NOTHING.clone())),
    }
}

/// The background's part, for every version of an item.
pub(crate) fn measure(engine: &Arc<Inner>, id: CollectionId) -> Result<()> {
    let item = items::lookup(engine, id)?;
    let mut from = folder_content(engine, item.as_ref());
    let mut start = match from {
        Some(from) => start_list(engine, item.as_ref(), from)?,
        None => None,
    };
    if start.is_none() {
        // Reading the folder tells. While something else uses it there is no
        // answer; it is asked for again when the item is shown again.
        let Some(found) = observe::compare(engine, id)? else { return Ok(()) };
        from = folder_content(engine, item.as_ref());
        start = match from {
            Some(from) if from != found.build_id() => start_list(engine, item.as_ref(), from)?,
            _ => Some(found),
        };
    }
    let Some(start) = start.filter(|start| Some(start.build_id()) == from) else { return Ok(()) };
    let targets = versions::by_interest(
        &versions::offers(engine, id)?,
        &engine.db.kept_versions(id)?,
        &versions::known_versions(engine, id)?,
    );
    let until = Instant::now() + SLICE;
    let go_on = || Instant::now() < until && !engine.jobs.background.is_stopping();
    let done = work(engine, id, item.as_ref(), &start, &targets, go_on)?;
    if done.news {
        engine.emit(Event::ItemChanged(id));
    }
    if !done.all {
        engine.jobs.background.submit(Task::Measure(id));
    }
    Ok(())
}

#[derive(Default)]
struct Done {
    /// Every target was looked at.
    all: bool,
    /// Something was found out that was not known before.
    news: bool,
    /// Targets of which every block is here. Told directly, because what is
    /// remembered can be forgotten again at any moment.
    complete: Vec<BuildId>,
}

/// Works out the targets that are not known yet for as long as `go_on` says.
fn work(
    engine: &Inner,
    id: CollectionId,
    item: Option<&ItemRecord>,
    start: &Arc<Manifest>,
    targets: &[BuildId],
    go_on: impl Fn() -> bool,
) -> Result<Done> {
    let from = start.build_id();
    let installed = item.map(|item| items::applied(engine, item)).transpose()?.flatten();
    // An update leaves the user's own files alone, so it takes nothing from
    // them either, unless one is in the place of a file of the new version.
    let has_others = installed.as_ref().is_some_and(|i| start.files.iter().any(|file| i.file(&file.path).is_none()));
    let mut done = Done { all: true, ..Done::default() };
    let mut prepared = None;
    for target in targets {
        if let Some(known) = engine.versions.get(id, from, *target) {
            done.complete.extend(known.filter(|known| known.complete).map(|_| *target));
            continue;
        }
        if !go_on() {
            done.all = false;
            break;
        }
        // Asked first: whatever changes from here on makes the result outdated.
        let generation = engine.versions.0.lock().generation;
        let (present, store) = prepared.get_or_insert_with(|| (chunk_set(start), open_store(engine)));
        let chunking = item.map(|item| item.installation.chunking);
        let result = match engine.db.manifest(*target, chunking)? {
            Some(target) if has_others => {
                let managed = managed_base(start, installed.as_deref(), &target)?;
                Some(compare(&managed, &target, &chunk_set(&managed), store.as_deref())?)
            }
            Some(target) => Some(compare(start, &target, present, store.as_deref())?),
            None => None,
        };
        engine.versions.put(id, from, *target, result, generation);
        done.complete.extend(result.filter(|found| found.complete).map(|_| *target));
        done.news = true;
    }
    Ok(done)
}

fn open_store(engine: &Inner) -> Option<Arc<ChunkStore>> {
    // Without the store only the folder's own content counts.
    engine.store().map_err(|error| tracing::warn!(%error, "kept versions cannot be read")).ok()
}

fn compare(
    start: &Manifest,
    target: &Manifest,
    present: &HashSet<ContentHash>,
    store: Option<&ChunkStore>,
) -> Result<Measured> {
    let mut missing: Vec<BlobRef> = match store {
        Some(store) => store.missing_blobs(target, present)?,
        None => {
            let mut seen = HashSet::new();
            let chunks = target.files.iter().flat_map(|file| &file.chunks);
            let new = chunks.filter(|chunk| !present.contains(&chunk.hash) && seen.insert(chunk.hash));
            new.map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len }).collect()
        }
    };
    // Cut into other blocks, a file that is there as a whole has none of its
    // blocks here. The plan knows.
    if start.chunking != target.chunking && !missing.is_empty() {
        let needed: HashSet<BlobRef> = udm_delta::plan(start, target)?.needed_blobs().into_iter().collect();
        missing.retain(|blob| needed.contains(blob));
    }
    let download_bytes = missing.iter().map(|blob| u64::from(blob.len)).sum();
    Ok(Measured { download_bytes, complete: missing.is_empty() })
}

/// The installed version and the kept ones of which every block is on this
/// device, so that they can be offered to others. May take a while.
pub(crate) fn complete_here(engine: &Inner, item: &ItemRecord) -> Result<Vec<BuildId>> {
    let Some(from) = folder_content(engine, Some(item)) else { return Ok(Vec::new()) };
    let Some(start) = start_list(engine, Some(item), from)? else { return Ok(Vec::new()) };
    let kept = engine.db.kept_versions(item.id())?;
    let mut builds: Vec<BuildId> = item.installation.base_build.into_iter().collect();
    builds.extend(kept.iter().map(|kept| kept.build).filter(|build| Some(*build) != item.installation.base_build));
    Ok(work(engine, item.id(), Some(item), &start, &builds, || true)?.complete)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_from_before_a_change_is_not_remembered() {
        let state = State::default();
        let (id, from, target) = (CollectionId::new(), BuildId([1; 32]), BuildId([2; 32]));
        let result = Some(Measured { download_bytes: 5, complete: false });
        let before = state.0.lock().generation;
        state.forget();
        state.put(id, from, target, result, before);
        assert_eq!(state.get(id, from, target), None);
        let before = state.0.lock().generation;
        state.forget_item(id);
        state.put(id, from, target, result, before);
        assert_eq!(state.get(id, from, target), None);

        let now = state.0.lock().generation;
        state.put(id, from, target, result, now);
        assert_eq!(state.get(id, from, target), Some(result));
        // From another content of the folder, everything is different.
        state.put(id, target, target, None, now);
        assert_eq!((state.get(id, from, target), state.get(id, target, target)), (None, Some(None)));
    }
}
