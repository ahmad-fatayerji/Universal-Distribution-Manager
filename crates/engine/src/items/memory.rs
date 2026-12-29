//! What is remembered while the app runs, so that lists are quick to answer:
//! the state of each folder and the file lists in use.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use udm_core::{BuildId, ChunkRef, ChunkingParams, CollectionId, FileEntry, Manifest};
use udm_integrations::FolderWatcher;
use udm_storage::StoreUsage;

/// File lists kept in memory. The one used last stays even if it is larger.
const MAX_MANIFEST_BYTES: u64 = 256 * 1024 * 1024;

/// What the folder holds, as far as is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OnDisk {
    /// The installed files, perhaps with files of the user's own beside them.
    Installed,
    /// Something else: this content, if a comparison has said which.
    Changed(Option<BuildId>),
}

/// What is remembered about one item.
#[derive(Default)]
pub(super) struct Memory {
    /// `None` until looked at.
    pub on_disk: Option<OnDisk>,
    /// The folder has to be compared, but something else was using it.
    pub stale: bool,
    /// The watcher said that the folder disappeared.
    pub gone: bool,
    /// An update of this folder waits for a decision. `None` until looked at.
    pub interrupted: Option<bool>,
    /// Held while looking at that.
    pub looking: Arc<Mutex<()>>,
}

#[derive(Default)]
pub(crate) struct State {
    memory: Mutex<HashMap<CollectionId, Memory>>,
    pub(super) manifests: Mutex<Manifests>,
    usage: Mutex<Usage>,
    pub(super) watcher: Mutex<Option<Arc<FolderWatcher>>>,
    /// Watched paths, to tell whose change was reported.
    pub(super) watched: Mutex<HashMap<PathBuf, CollectionId>>,
}

/// The answer of the chunk store, and how often it has become outdated.
#[derive(Default)]
struct Usage {
    generation: u64,
    known: Option<Arc<StoreUsage>>,
}

impl State {
    /// Reads or changes what is remembered. `work` must not call back.
    pub(super) fn with<T>(&self, id: CollectionId, work: impl FnOnce(&mut Memory) -> T) -> T {
        work(self.memory.lock().entry(id).or_default())
    }

    pub(super) fn forget(&self, id: CollectionId) {
        self.memory.lock().remove(&id);
    }

    pub(super) fn rename(&self, old: CollectionId, new: CollectionId) {
        {
            let mut memory = self.memory.lock();
            if let Some(known) = memory.remove(&old) {
                memory.insert(new, known);
            }
        }
        for id in self.watched.lock().values_mut().filter(|id| **id == old) {
            *id = new;
        }
    }

    /// Items to compare again; they no longer count as waiting.
    pub(super) fn take_stale(&self) -> Vec<CollectionId> {
        let mut memory = self.memory.lock();
        let stale = memory.iter_mut().filter_map(|(id, item)| std::mem::take(&mut item.stale).then_some(*id));
        stale.collect()
    }

    /// Looks again whether an update waits: for `id`, and wherever one did,
    /// because a job may have resolved it.
    pub(super) fn recheck_interrupted(&self, id: Option<CollectionId>) {
        for (item, known) in self.memory.lock().iter_mut() {
            if Some(*item) == id || known.interrupted == Some(true) {
                known.interrupted = None;
            }
        }
    }

    /// What the store last said, or the generation to pass to
    /// [`State::remember_usage`] with its answer.
    pub(super) fn usage(&self) -> Result<Arc<StoreUsage>, u64> {
        let usage = self.usage.lock();
        usage.known.clone().ok_or(usage.generation)
    }

    /// Ignored if the store has changed since `generation`.
    pub(super) fn remember_usage(&self, generation: u64, known: Arc<StoreUsage>) {
        let mut usage = self.usage.lock();
        if usage.generation == generation {
            usage.known = Some(known);
        }
    }

    pub(crate) fn forget_usage(&self) {
        let mut usage = self.usage.lock();
        *usage = Usage { generation: usage.generation + 1, known: None };
    }
}

/// File lists by build and block size, the least recently used forgotten first.
#[derive(Default)]
pub(super) struct Manifests {
    lists: HashMap<(BuildId, ChunkingParams), Kept>,
    bytes: u64,
    clock: u64,
}

struct Kept {
    manifest: Arc<Manifest>,
    bytes: u64,
    used: u64,
}

fn size_in_memory(manifest: &Manifest) -> u64 {
    let names: usize = manifest.files.iter().map(|file| file.path.as_str().len()).sum();
    let files = manifest.files.len() * size_of::<FileEntry>();
    (names + files + manifest.chunk_count() * size_of::<ChunkRef>()) as u64
}

impl Manifests {
    pub(super) fn get(&mut self, build: BuildId, chunking: ChunkingParams) -> Option<Arc<Manifest>> {
        self.clock += 1;
        let kept = self.lists.get_mut(&(build, chunking))?;
        kept.used = self.clock;
        Some(kept.manifest.clone())
    }

    pub(super) fn put(&mut self, build: BuildId, chunking: ChunkingParams, manifest: Arc<Manifest>) {
        self.put_within(MAX_MANIFEST_BYTES, build, chunking, manifest);
    }

    fn put_within(&mut self, limit: u64, build: BuildId, chunking: ChunkingParams, manifest: Arc<Manifest>) {
        self.clock += 1;
        let bytes = size_in_memory(&manifest);
        let replaced = self.lists.insert((build, chunking), Kept { manifest, bytes, used: self.clock });
        self.bytes = self.bytes + bytes - replaced.map_or(0, |old| old.bytes);
        while self.bytes > limit && self.lists.len() > 1 {
            let oldest = self.lists.iter().min_by_key(|(_, kept)| kept.used).map(|(key, _)| *key);
            if let Some(old) = oldest.and_then(|key| self.lists.remove(&key)) {
                self.bytes -= old.bytes;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};

    use super::*;

    #[test]
    fn file_lists_are_kept_up_to_a_limit() {
        let list = |seed: u64| Arc::new(Tree::new().file("a", random_bytes(seed, 50_000)).manifest(TEST_CHUNKING));
        // One byte too few for all three.
        let limit = (1..=3).map(|seed| size_in_memory(&list(seed))).sum::<u64>() - 1;
        let mut lists = Manifests::default();
        let put = |lists: &mut Manifests, seed: u64| {
            let manifest = list(seed);
            let build = manifest.build_id();
            lists.put_within(limit, build, TEST_CHUNKING, manifest);
            build
        };
        let (first, second) = (put(&mut lists, 1), put(&mut lists, 2));
        assert!(lists.get(first, TEST_CHUNKING).is_some(), "used last now");
        let third = put(&mut lists, 3);
        assert!(lists.get(second, TEST_CHUNKING).is_none(), "the least recently used one went");
        assert!(lists.get(first, TEST_CHUNKING).is_some() && lists.get(third, TEST_CHUNKING).is_some());
        assert_eq!(put(&mut lists, 3), third);
        assert_eq!(lists.bytes, lists.lists.values().map(|kept| kept.bytes).sum::<u64>());
        let large = list(4);
        lists.put_within(1, large.build_id(), TEST_CHUNKING, large.clone());
        assert_eq!(lists.lists.len(), 1, "one always stays");
    }

    #[test]
    fn an_answer_from_before_a_change_is_not_remembered() {
        let state = State::default();
        let usage = || Arc::new(StoreUsage { collections: HashMap::new(), temporary_bytes: 0 });
        let Err(before) = state.usage() else { panic!("nothing is known yet") };
        state.forget_usage();
        state.remember_usage(before, usage());
        let Err(now) = state.usage() else { panic!("the store changed while it was asked") };
        state.remember_usage(now, usage());
        assert!(state.usage().is_ok());
    }
}
