//! What others get: the offers, file lists and blocks of the items that are
//! shared with them, and the upload jobs that show it happening.
//!
//! Peers ask block by block, so everything needed to answer is prepared once
//! and kept until the item changes. Only blocks of versions that are offered are
//! ever handed out, and each is verified as it is read: add-on files and local
//! changes cannot be fetched.
//!
//! All locks here are leaves; none is held while a file or the store is read.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use udm_api::{JobKind, JobOutcome};
use udm_core::{
    BlobRef, BlobSource, BuildId, CollectionId, ContentHash, DeviceId, Error, ErrorKind, Manifest, Phase, Progress,
    Result, codec,
};
use udm_manifest::FolderBlobs;
use udm_network::{BuildOffer, CollectionOffer};
use udm_storage::ChunkStore;

use super::wire::Card;
use super::{cards, facts, releases};
use crate::jobs::{self, JobContext, JobSpec};
use crate::{Inner, items, versions};

/// What one answer may carry.
const MAX_OFFERED_COLLECTIONS: usize = 1024;
const MAX_OFFERED_BUILDS: usize = 256;
const MAX_OFFERED_CLAIMS: usize = 16;
/// An upload job ends after this long without a block being asked for.
const QUIET: Duration = Duration::from_secs(3);
const UPLOAD_TICK: Duration = Duration::from_millis(200);

/// What an item offers and what is told about it, as of its last change.
pub(super) struct Offering {
    pub builds: Vec<BuildOffer>,
    /// The blocks of those builds: all that may be read for this item.
    blocks: HashSet<ContentHash>,
    /// The item's folder and what its files hold, if it has both.
    folder: Option<(PathBuf, Arc<Manifest>)>,
    pub card: Option<Card>,
    /// Changes when anything a peer is told changes.
    digest: ContentHash,
}

#[derive(Default)]
pub(super) struct Serving {
    offerings: Mutex<HashMap<CollectionId, Slot>>,
    prepared: Condvar,
    gates: Mutex<HashMap<CollectionId, Arc<Gate>>>,
    uploads: Mutex<HashMap<CollectionId, Arc<Upload>>>,
}

#[derive(Default)]
struct Slot {
    /// Counts the changes, so that an offering prepared meanwhile does not pass
    /// for a current one.
    generation: u64,
    /// The last one that was prepared.
    offering: Option<Arc<Offering>>,
    /// Nothing changed since then.
    current: bool,
    /// A thread is preparing it. All others that need it wait for that.
    preparing: bool,
    /// What those who may see the item were last told there is.
    announced: Option<ContentHash>,
}

impl Slot {
    fn outdated(&mut self) {
        self.generation += 1;
        self.current = false;
    }
}

impl Serving {
    /// The item changed.
    pub(super) fn outdated(&self, id: CollectionId) {
        self.offerings.lock().entry(id).or_default().outdated();
        // The folder's index describes the old content.
        let gate = self.gates.lock().get(&id).cloned();
        if let Some(gate) = gate {
            gate.let_go();
        }
    }

    /// Whose releases count, and so what is offered, may have changed.
    pub(super) fn all_outdated(&self) {
        self.offerings.lock().values_mut().for_each(Slot::outdated);
    }

    /// The item is gone, or has another id now.
    pub(super) fn forget(&self, id: CollectionId) {
        self.outdated(id);
        self.offerings.lock().remove(&id);
    }

    /// A device that may download the item asked for something of it.
    pub(super) fn asked(&self, id: CollectionId, device: DeviceId) {
        let upload = self.upload(id);
        upload.state.lock().devices.insert(device, Instant::now());
    }

    fn upload(&self, id: CollectionId) -> Arc<Upload> {
        self.uploads.lock().entry(id).or_default().clone()
    }

    fn gate(&self, id: CollectionId) -> Arc<Gate> {
        self.gates.lock().entry(id).or_default().clone()
    }
}

/// The turn to prepare an offering, given back however that ends.
struct Turn<'a>(&'a Serving, CollectionId);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        if let Some(slot) = self.0.offerings.lock().get_mut(&self.1) {
            slot.preparing = false;
        }
        self.0.prepared.notify_all();
    }
}

/// What an item offers now. Preparing that takes a moment for a large folder,
/// so it happens once however many ask.
pub(super) fn offering(engine: &Arc<Inner>, id: CollectionId) -> Result<Arc<Offering>> {
    let serving = &engine.sharing.serving;
    let (generation, last) = {
        let mut slots = serving.offerings.lock();
        loop {
            let slot = slots.entry(id).or_default();
            if let Some(found) = slot.offering.as_ref().filter(|_| slot.current) {
                return Ok(found.clone());
            }
            if !slot.preparing {
                slot.preparing = true;
                break (slot.generation, slot.offering.clone());
            }
            serving.prepared.wait(&mut slots);
        }
    };
    let _turn = Turn(serving, id);
    let made = prepare(engine, id, last)?;
    let mut slots = serving.offerings.lock();
    // Gone if the item was removed meanwhile.
    if let Some(slot) = slots.get_mut(&id) {
        slot.offering = Some(made.clone());
        slot.current = slot.generation == generation;
    }
    Ok(made)
}

fn prepare(engine: &Arc<Inner>, id: CollectionId, last: Option<Arc<Offering>>) -> Result<Arc<Offering>> {
    let item = items::lookup(engine, id)?;
    if item.as_ref().is_some_and(|item| versions::measure::folder_content(engine, Some(item)).is_none()) {
        // The folder has changed, but nobody has looked at how. That may read
        // many files, so it is not done while a peer waits; the item counts as
        // changed again afterwards. Until then what was offered before still
        // stands: every block is verified before it is sent.
        engine.jobs.background.submit(jobs::Task::Compare(id));
        if let Some(last) = last {
            return Ok(last);
        }
    }
    let releases = releases::known(engine, id)?;
    let mut made =
        Offering { builds: Vec::new(), blocks: HashSet::new(), folder: None, card: None, digest: ContentHash([0; 32]) };
    let mut offered = Vec::new();
    if let Some(item) = &item {
        let current = facts(engine)?;
        let signed = releases.by_build(id, &current);
        offered = versions::measure::complete_here(engine, item)?;
        offered.truncate(MAX_OFFERED_BUILDS);
        for &build in &offered {
            let Some(manifest) = items::manifest(engine, item, build)? else { continue };
            made.blocks.extend(manifest.files.iter().flat_map(|file| &file.chunks).map(|chunk| chunk.hash));
            let mut claims = cards::own_claims(engine, id, build)?;
            claims.truncate(MAX_OFFERED_CLAIMS);
            made.builds.push(BuildOffer {
                build,
                total_size: manifest.total_size(),
                file_count: manifest.files.len() as u64,
                claims,
                release: signed.get(&build).map(|release| release.signed().clone()),
            });
        }
        if item.is_present()
            && let Some(applied) = items::applied(engine, item)?
        {
            made.folder = Some((item.root().to_owned(), applied));
        }
    }
    made.card = cards::card(engine, id, &offered, &releases)?;
    let said = postcard::to_allocvec(&(&made.builds, &made.card)).map_err(|e| Error::internal(e.to_string()))?;
    made.digest = ContentHash::of(&said);
    Ok(Arc::new(made))
}

/// Whether there is something new about an item since its people were last told
/// there is. They are taken to be told now.
pub(super) fn is_news(engine: &Arc<Inner>, id: CollectionId) -> Result<bool> {
    let now = offering(engine, id)?.digest;
    let mut slots = engine.sharing.serving.offerings.lock();
    Ok(slots.get_mut(&id).is_some_and(|slot| slot.announced.replace(now) != Some(now)))
}

pub(super) fn offers(engine: &Arc<Inner>, device: DeviceId) -> Result<Vec<CollectionOffer>> {
    let mut offers = Vec::new();
    for collection in facts(engine)?.shared_with(device) {
        let builds = offering(engine, collection)?.builds.clone();
        if !builds.is_empty() {
            offers.push(CollectionOffer { collection, builds });
        }
        if offers.len() == MAX_OFFERED_COLLECTIONS {
            break;
        }
    }
    Ok(offers)
}

pub(super) fn manifest(engine: &Arc<Inner>, id: CollectionId, build: BuildId) -> Result<Option<Vec<u8>>> {
    if !offering(engine, id)?.builds.iter().any(|offered| offered.build == build) {
        return Ok(None);
    }
    let Some(item) = items::lookup(engine, id)? else { return Ok(None) };
    items::manifest(engine, &item, build)?.map(|manifest| codec::encode_manifest(&manifest)).transpose()
}

pub(super) fn blobs(engine: &Arc<Inner>, id: CollectionId) -> Result<Option<Arc<dyn BlobSource>>> {
    let offering = offering(engine, id)?;
    if offering.builds.is_empty() {
        return Ok(None);
    }
    let gate = engine.sharing.serving.gate(id);
    let upload = engine.sharing.serving.upload(id);
    let store = OnceLock::new();
    Ok(Some(Arc::new(Served { engine: engine.clone(), id, offering, gate, upload, store })))
}

/// The content of one item, for one request.
struct Served {
    engine: Arc<Inner>,
    id: CollectionId,
    offering: Arc<Offering>,
    gate: Arc<Gate>,
    upload: Arc<Upload>,
    /// Looked up once a request needs it: finding it reads the settings.
    store: OnceLock<Arc<ChunkStore>>,
}

impl Served {
    fn read_store(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let store = match self.store.get() {
            Some(store) => store,
            None => {
                let found = self.engine.store()?;
                self.store.get_or_init(|| found)
            }
        };
        store.read(blob)
    }
}

impl BlobSource for Served {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.offering.blocks.contains(&blob.hash)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let absent = || Error::new(ErrorKind::MissingData, "this data is not offered");
        if !self.contains(blob) {
            return Err(absent());
        }
        let from_folder = self.offering.folder.as_ref().and_then(|folder| self.gate.read(folder, blob));
        let bytes = match from_folder {
            Some(bytes) => bytes,
            None => self.read_store(blob)?,
        };
        self.upload.sent(&self.engine, self.id, &self.gate, bytes.len() as u64);
        Ok(bytes)
    }
}

/// Guards the files of one folder, so that an update can have them closed.
#[derive(Default)]
struct Gate {
    state: Mutex<GateState>,
    idle: Condvar,
}

#[derive(Default)]
struct GateState {
    paused: u32,
    reading: u32,
    /// The folder with the content it is read as. Keeps files open between
    /// requests.
    folder: Option<(Arc<Manifest>, Open)>,
}

/// Opened by the first of many threads that need it at once.
type Open = Arc<OnceLock<Option<FolderBlobs>>>;

/// Counts a read out again, however it ends.
struct Reading<'a>(&'a Gate);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.state.lock().reading -= 1;
        self.0.idle.notify_all();
    }
}

impl Gate {
    /// `None` if the folder is closed or does not have the block any more.
    fn read(&self, (root, content): &(PathBuf, Arc<Manifest>), blob: &BlobRef) -> Option<Vec<u8>> {
        {
            let mut state = self.state.lock();
            if state.paused > 0 {
                return None;
            }
            state.reading += 1;
        }
        // Declared before the folder, so that the files are let go of before the
        // read counts as over.
        let _reading = Reading(self);
        let open = self.folder(content);
        let folder = open.get_or_init(|| FolderBlobs::new(root, content.clone()).ok());
        match folder {
            Some(folder) => folder.read(blob).ok(),
            None => {
                // It may be there again next time.
                self.let_go();
                None
            }
        }
    }

    fn folder(&self, content: &Arc<Manifest>) -> Open {
        let mut state = self.state.lock();
        if let Some((_, open)) = state.folder.as_ref().filter(|(of, _)| Arc::ptr_eq(of, content)) {
            return open.clone();
        }
        let open = Open::default();
        if state.paused == 0 {
            state.folder = Some((content.clone(), open.clone()));
        }
        open
    }

    /// Closes the files that no read is using.
    fn let_go(&self) {
        let folder = self.state.lock().folder.take();
        drop(folder);
    }
}

/// While this lives, peers get nothing from the item's folder.
pub(crate) struct ServingPaused(Arc<Gate>);

impl Drop for ServingPaused {
    fn drop(&mut self) {
        self.0.state.lock().paused -= 1;
    }
}

pub(super) fn pause(engine: &Inner, id: CollectionId) -> ServingPaused {
    close(engine.sharing.serving.gate(id))
}

/// Waits for reads under way and lets go of the folder.
fn close(gate: Arc<Gate>) -> ServingPaused {
    let mut state = gate.state.lock();
    state.paused += 1;
    while state.reading > 0 {
        gate.idle.wait(&mut state);
    }
    state.folder = None;
    drop(state);
    ServingPaused(gate)
}

/// The activity of one item towards others.
#[derive(Default)]
struct Upload {
    bytes: AtomicU64,
    state: Mutex<UploadState>,
}

#[derive(Default)]
struct UploadState {
    /// A job is showing this.
    shown: bool,
    last: Option<Instant>,
    devices: HashMap<DeviceId, Instant>,
}

/// The job that shows an upload. However it ends, or if it never starts, the
/// next block that is sent brings another one.
struct Shown {
    upload: Arc<Upload>,
    gate: Arc<Gate>,
}

impl Drop for Shown {
    fn drop(&mut self) {
        let mut state = self.upload.state.lock();
        state.shown = false;
        state.devices.retain(|_, last| last.elapsed() < QUIET);
        drop(state);
        // Files are not kept open for nobody.
        self.gate.let_go();
    }
}

impl Upload {
    fn sent(self: &Arc<Self>, engine: &Arc<Inner>, id: CollectionId, gate: &Arc<Gate>, bytes: u64) {
        let shown = {
            let mut state = self.state.lock();
            state.last = Some(Instant::now());
            std::mem::replace(&mut state.shown, true)
        };
        if !shown {
            self.bytes.store(0, Ordering::Relaxed);
        }
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        if shown {
            return;
        }
        let shown = Shown { upload: self.clone(), gate: gate.clone() };
        let name = engine.db.collection(id).ok().flatten().map_or_else(String::new, |c| c.name);
        let spec = JobSpec::new(JobKind::Upload, name).about(id).transient();
        jobs::start(engine, spec, move |_, job| shown.run(job));
    }
}

impl Shown {
    /// Runs as long as blocks are being asked for.
    fn run(self, job: &JobContext) -> Result<JobOutcome> {
        job.set_cancellable(false);
        let upload = self.upload.clone();
        job.count_peers(Arc::new(move || {
            let state = upload.state.lock();
            state.devices.values().filter(|last| last.elapsed() < QUIET).count() as u32
        }));
        loop {
            job.ctx.check()?;
            let done_bytes = self.upload.bytes.load(Ordering::Relaxed);
            job.ctx.report(Progress { done_bytes, ..Progress::new(Phase::Downloading) });
            if self.upload.state.lock().last.is_none_or(|last| last.elapsed() >= QUIET) {
                return Ok(JobOutcome::Done);
            }
            std::thread::sleep(UPLOAD_TICK);
        }
    }
}

#[cfg(test)]
mod tests {
    use udm_core::testkit::{TEST_CHUNKING, Tree, random_bytes};

    use super::*;

    #[test]
    fn a_paused_folder_has_no_open_files_until_it_is_resumed() {
        let tree = Tree::new().file("sub/data.pak", random_bytes(1, 20_000));
        let temp = tree.materialize();
        let root = temp.path().join("item");
        std::fs::create_dir(&root).unwrap();
        tree.write_to(&root);
        let content = Arc::new(tree.manifest(TEST_CHUNKING));
        let blob = content.files[0].chunks[0];
        let blob = BlobRef { hash: blob.hash, len: blob.len };
        let folder = (root.clone(), content);
        let gate = Arc::new(Gate::default());
        assert!(gate.read(&folder, &blob).is_some());

        let paused = close(gate.clone());
        assert!(gate.read(&folder, &blob).is_none());
        std::fs::rename(&root, temp.path().join("moved")).unwrap();
        std::fs::rename(temp.path().join("moved"), &root).unwrap();
        drop(paused);
        assert!(gate.read(&folder, &blob).is_some());

        // A changed file is not sent.
        std::fs::write(root.join("sub/data.pak"), random_bytes(2, 20_000)).unwrap();
        assert!(gate.read(&folder, &blob).is_none());
    }
}
