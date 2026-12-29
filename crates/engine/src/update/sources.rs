//! Where the data of an update comes from: the patch file, the chunk store and
//! other devices, in this order. Devices deliver into the chunk store, which
//! also makes downloads resumable.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use udm_api::{PeerRef, Presence};
use udm_core::{
    BlobRef, BlobSink, BlobSource, CollectionId, ContentHash, DeviceId, Error, ErrorKind, Manifest, OpContext, RelPath,
    Result, UpdatePlan, chunk_reader,
};
use udm_manifest::FolderBlobs;
use udm_patch::PatchFile;
use udm_platform::SafeRoot;
use udm_storage::{ChunkStore, OwnerSink, chunk_set};

use crate::jobs::JobContext;
use crate::target::Target;
use crate::{Inner, keeping, sharing};

pub(super) fn is_reachable(peers: &[PeerRef]) -> bool {
    peers.iter().any(|peer| peer.presence != Presence::Offline)
}

/// What has to be obtained for an update beside what the folder holds.
pub(super) struct Needs {
    /// Blocks the plan needs that neither the patch nor the store has.
    pub remote: Vec<BlobRef>,
    /// Original files behind add-ons that are to be stored, so that they can be
    /// restored offline: from the patch, or from another device.
    pub originals_from_patch: Vec<BlobRef>,
    pub originals_remote: Vec<BlobRef>,
    /// Originals that the folder has as whole files, but cut differently, as
    /// `(path in the base version, path in the folder)`.
    pub originals_in_folder: Vec<(RelPath, RelPath)>,
    /// Blocks of originals that other files of the folder have.
    pub originals_among_files: Vec<BlobRef>,
    /// The version stays the same, so originals that nobody has were lost
    /// before and must not hold the update back.
    originals_optional: bool,
}

impl Needs {
    pub(super) fn of(engine: &Inner, target: &Target, managed: &Manifest, plan: &UpdatePlan) -> Result<Self> {
        let patch = target.patch.as_deref();
        let in_patch = |blob: &BlobRef| patch.is_some_and(|patch| patch.contains(blob));
        let current = target.item.as_ref().and_then(|item| item.installation.base_build);
        let mut needs = Needs {
            remote: plan.needed_blobs().into_iter().filter(|blob| !in_patch(blob)).collect(),
            originals_from_patch: Vec::new(),
            originals_remote: Vec::new(),
            originals_in_folder: Vec::new(),
            originals_among_files: Vec::new(),
            originals_optional: current == Some(target.base.build_id()),
        };
        let has_add_ons = target.base.build_id() != target.composed.build_id();
        if needs.remote.is_empty() && !has_add_ons {
            return Ok(needs);
        }
        let store = engine.store()?;
        if !needs.remote.is_empty() {
            let missing: HashSet<BlobRef> =
                store.missing_blobs(&target.files, &chunk_set(managed))?.into_iter().collect();
            needs.remote.retain(|blob| missing.contains(blob));
        }
        if has_add_ons {
            needs.originals(&store, target, managed)?;
        }
        Ok(needs)
    }

    fn originals(&mut self, store: &ChunkStore, target: &Target, managed: &Manifest) -> Result<()> {
        // All of them, whatever the folder holds now: what is in another file
        // today may be written over tomorrow.
        let missing = store.missing(keeping::original_blocks(&target.base, &target.composed))?;
        if missing.is_empty() {
            return Ok(());
        }
        let mut wanted: HashSet<ContentHash> = missing.iter().map(|blob| blob.hash).collect();
        let files: HashMap<ContentHash, &RelPath> = managed.files.iter().map(|file| (file.hash, &file.path)).collect();
        for original in keeping::hidden_originals(&target.base, &target.composed) {
            if let Some(path) = files.get(&original.hash)
                && original.chunks.iter().any(|chunk| wanted.contains(&chunk.hash))
            {
                self.originals_in_folder.push((original.path.clone(), (*path).clone()));
                for chunk in &original.chunks {
                    wanted.remove(&chunk.hash);
                }
            }
        }
        let here = chunk_set(managed);
        for blob in missing.into_iter().filter(|blob| wanted.contains(&blob.hash)) {
            if here.contains(&blob.hash) {
                self.originals_among_files.push(blob);
                continue;
            }
            match target.patch.as_deref() {
                Some(patch) if patch.contains(&blob) => self.originals_from_patch.push(blob),
                _ => self.originals_remote.push(blob),
            }
        }
        Ok(())
    }

    /// Blocks to ask other devices for, each once.
    pub(super) fn downloads(&self, reachable: bool) -> Vec<BlobRef> {
        let originals = (!self.originals_optional || reachable).then_some(&self.originals_remote);
        let mut blobs: Vec<BlobRef> = self.remote.iter().chain(originals.into_iter().flatten()).copied().collect();
        blobs.sort_unstable();
        blobs.dedup();
        blobs
    }
}

/// Stores the originals that are on this computer: from the patch and from
/// files of the folder that are cut differently.
pub(super) fn save_local_originals(
    needs: &Needs,
    target: &Target,
    managed: &Arc<Manifest>,
    sink: &OwnerSink,
    ctx: &OpContext,
) -> Result<()> {
    if let Some(patch) = &target.patch {
        for blob in &needs.originals_from_patch {
            ctx.check()?;
            sink.put(blob, &patch.read(blob)?)?;
        }
    }
    if !needs.originals_among_files.is_empty() {
        let files = FolderBlobs::new(&target.root, managed.clone())?;
        for blob in &needs.originals_among_files {
            ctx.check()?;
            sink.put(blob, &files.read(blob)?)?;
        }
    }
    if needs.originals_in_folder.is_empty() {
        return sink.flush();
    }
    let folder = SafeRoot::open(&target.root)?;
    for (original, path) in &needs.originals_in_folder {
        let unreadable = Error::io("could not read", folder.native(path));
        let mut hasher = udm_core::Hasher::new();
        chunk_reader(folder.open_file(path)?, target.base.chunking, unreadable, |chunk, bytes| {
            ctx.check()?;
            hasher.update(bytes);
            sink.put(&BlobRef { hash: chunk.hash, len: chunk.len }, bytes)
        })?;
        if target.base.file(original).is_none_or(|entry| entry.hash != hasher.finish()) {
            return Err(Error::new(ErrorKind::SourceChanged, format!("{path} changed in the meantime")));
        }
    }
    sink.flush()
}

/// Downloads `blobs` into `landing`, as far as they are not there.
pub(super) fn download(
    engine: &Inner,
    collection: Option<CollectionId>,
    peers: &[PeerRef],
    blobs: &[BlobRef],
    landing: OwnerSink,
    job: &JobContext,
) -> Result<()> {
    let online: Vec<DeviceId> =
        peers.iter().filter(|peer| peer.presence != Presence::Offline).map(|peer| peer.id).collect();
    let Some(collection) = collection.filter(|_| !online.is_empty()) else {
        let message = "some data is on none of the devices that can be reached";
        return Err(Error::new(ErrorKind::MissingData, message));
    };
    let remote = sharing::download(engine, collection, &online, Arc::new(landing), job)?;
    job.set_pausable(true);
    let result = remote.prepare(blobs, &job.ctx);
    job.set_pausable(false);
    result
}

/// The patch and then the store, as the transaction sees them.
pub(super) struct Sources {
    pub patch: Option<Arc<PatchFile>>,
    pub store: Arc<ChunkStore>,
}

impl Sources {
    pub(super) fn in_patch(&self, blob: &BlobRef) -> bool {
        self.patch.as_ref().is_some_and(|patch| patch.contains(blob))
    }
}

impl BlobSource for Sources {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.in_patch(blob) || self.store.contains(blob)
    }

    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        match &self.patch {
            Some(patch) if patch.contains(blob) => patch.read(blob),
            _ => self.store.read(blob),
        }
    }
}
