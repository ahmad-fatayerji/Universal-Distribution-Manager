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
use udm_storage::{ChunkStore, Lasting, chunk_set};
use udm_transactions::managed_base;

use crate::items::{self, ItemRecord, OnDisk, observe};
use crate::jobs::Task;
use crate::{Inner, versions};

/// How long a list waits for sizes that are not known yet.
const MOMENT: Duration = Duration::from_millis(100);
/// Folders with more blocks than this are left to the background at once, but
/// for the kept versions, for which a list waits this long.
const QUICK_BLOCKS: u64 = 300_000;
const PATIENCE: Duration = Duration::from_secs(2);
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
    /// Everything is in the folder, or in the store and held there for this
    /// very item. What is stored for nobody, for an unfinished download or for
    /// another item can go at any moment, so nothing is promised about it.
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
/// and leaves the others to the background. The first `certain` of them are
/// worth waiting for: they are the kept versions, and a list says nothing about
/// whether they can be restored that it does not know. They are few, and only
/// what the folder does not have is looked up.
///
/// Returns what was looked at. What is remembered can be forgotten at any
/// moment, so the list goes by this first.
pub(super) fn measure_briefly(
    engine: &Inner,
    id: CollectionId,
    item: Option<&ItemRecord>,
    targets: &[BuildId],
    certain: usize,
) -> HashMap<BuildId, Option<Measured>> {
    let until = Instant::now() + MOMENT;
    let (first, rest) = targets.split_at(certain.min(targets.len()));
    let mut results = HashMap::new();
    let Some(from) = folder_content(engine, item) else {
        engine.jobs.background.submit(Task::Measure(id));
        // Whatever the folder holds by now, what is stored in full can be
        // restored. That is what a safety copy is for.
        let from_store = work(engine, id, item, &NOTHING, first, || Instant::now() < until + PATIENCE);
        let measured = from_store.into_iter().flat_map(|done| done.measured);
        results.extend(measured.filter(|(_, result)| result.is_some_and(|result| result.complete)));
        return results;
    };
    if targets.iter().all(|target| engine.versions.get(id, from, *target).is_some()) {
        results.extend(targets.iter().filter_map(|target| Some((*target, engine.versions.get(id, from, *target)?))));
        return results;
    }
    let quick = is_quick(engine, item, from);
    let done = start_list(engine, item, from).is_ok_and(|start| {
        start.is_some_and(|start| {
            let patience = until + PATIENCE;
            let first = work(engine, id, item, &start, first, || quick || Instant::now() < patience);
            let rest = work(engine, id, item, &start, rest, || quick && Instant::now() < until);
            let mut all = true;
            for done in [first, rest] {
                all &= done.as_ref().is_ok_and(|done| done.all);
                results.extend(done.into_iter().flat_map(|done| done.measured));
            }
            all
        })
    });
    if !done {
        engine.jobs.background.submit(Task::Measure(id));
    }
    results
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
    /// What is known about each target looked at, in their order. Told
    /// directly, because what is remembered can be forgotten again at any
    /// moment.
    measured: Vec<(BuildId, Option<Measured>)>,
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
    let (mut present, mut store) = (None, None);
    for target in targets {
        if let Some(known) = engine.versions.get(id, from, *target) {
            done.measured.push((*target, known));
            continue;
        }
        if !go_on() {
            done.all = false;
            break;
        }
        // Asked first: whatever changes from here on makes the result outdated.
        let generation = engine.versions.0.lock().generation;
        let present = present.get_or_insert_with(|| chunk_set(start));
        if store.as_ref().is_none_or(|(asked, _)| *asked != generation) {
            store = Some((generation, Stored::open(engine, id)));
        }
        let store = store.as_mut().and_then(|(_, store)| store.as_mut());
        let chunking = item.map(|item| item.installation.chunking);
        let result = match engine.db.manifest(*target, chunking)? {
            Some(target) if has_others => {
                let managed = managed_base(start, installed.as_deref(), &target)?;
                Some(compare(&managed, &target, &chunk_set(&managed), store)?)
            }
            Some(target) => Some(compare(start, &target, present, store)?),
            None => None,
        };
        engine.versions.put(id, from, *target, result, generation);
        done.measured.push((*target, result));
        done.news = true;
    }
    Ok(done)
}

/// The store, and what it holds for good for an item.
struct Stored {
    store: Arc<ChunkStore>,
    id: CollectionId,
    /// Only asked for when everything is there, which it seldom is.
    lasting: Option<Lasting>,
}

impl Stored {
    fn open(engine: &Inner, id: CollectionId) -> Option<Self> {
        // Without the store only the folder's own content counts.
        let store = engine.store().map_err(|error| tracing::warn!(%error, "kept versions cannot be read")).ok()?;
        Some(Self { store, id, lasting: None })
    }

    /// Those of `lacking` that are not here, and whether all others stay.
    fn compare(&mut self, lacking: Vec<BlobRef>) -> Result<(Vec<BlobRef>, bool)> {
        if lacking.is_empty() {
            return Ok((lacking, true));
        }
        let missing = self.store.missing(lacking.clone())?;
        if !missing.is_empty() {
            return Ok((missing, false));
        }
        let lasting = match &mut self.lasting {
            Some(lasting) => lasting,
            none => none.insert(self.store.lasting(self.id)?),
        };
        Ok((missing, self.store.passing(lasting, lacking)?.is_empty()))
    }
}

fn compare(
    start: &Manifest,
    target: &Manifest,
    present: &HashSet<ContentHash>,
    store: Option<&mut Stored>,
) -> Result<Measured> {
    let mut seen = HashSet::new();
    let chunks = target.files.iter().flat_map(|file| &file.chunks);
    let new = chunks.filter(|chunk| !present.contains(&chunk.hash) && seen.insert(chunk.hash));
    let mut lacking: Vec<BlobRef> = new.map(|chunk| BlobRef { hash: chunk.hash, len: chunk.len }).collect();
    // Cut into other blocks, a file that is there as a whole has none of its
    // blocks here. The plan knows.
    if start.chunking != target.chunking && !lacking.is_empty() {
        let needed: HashSet<BlobRef> = udm_delta::plan(start, target)?.needed_blobs().into_iter().collect();
        lacking.retain(|blob| needed.contains(blob));
    }
    let (missing, complete) = match store {
        Some(store) => store.compare(lacking)?,
        None => {
            let complete = lacking.is_empty();
            (lacking, complete)
        }
    };
    let download_bytes = missing.iter().map(|blob| u64::from(blob.len)).sum();
    Ok(Measured { download_bytes, complete })
}

/// The installed version and the kept ones of which every block is on this
/// device, so that they can be offered to others. May take a while.
pub(crate) fn complete_here(engine: &Inner, item: &ItemRecord) -> Result<Vec<BuildId>> {
    let Some(from) = folder_content(engine, Some(item)) else { return Ok(Vec::new()) };
    let Some(start) = start_list(engine, Some(item), from)? else { return Ok(Vec::new()) };
    let kept = engine.db.kept_versions(item.id())?;
    let mut builds: Vec<BuildId> = item.installation.base_build.into_iter().collect();
    builds.extend(kept.iter().map(|kept| kept.build).filter(|build| Some(*build) != item.installation.base_build));
    let measured = work(engine, item.id(), Some(item), &start, &builds, || true)?.measured;
    let complete = measured.into_iter().filter(|(_, result)| result.is_some_and(|result| result.complete));
    Ok(complete.map(|(build, _)| build).collect())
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
