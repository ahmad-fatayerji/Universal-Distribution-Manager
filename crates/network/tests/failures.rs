//! What a download does when things go wrong around it.

mod support;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use proptest::prelude::*;
use support::*;
use udm_core::codec::encode_manifest;
use udm_core::testkit::random_bytes;
use udm_core::{
    BlobRef, BlobSink, BlobSource, CancelToken, ChunkRef, ChunkingParams, CollectionId, ContentHash, DeviceId, Error,
    ErrorKind, FileAttributes, FileEntry, Manifest, MemoryBlobs, OpContext, Progress, Result,
};
use udm_network::Settings;

/// A store that takes its time, may be full, and knows what is safely stored.
#[derive(Default)]
struct Landing {
    blobs: MemoryBlobs,
    /// Blobs that fit, if limited.
    space: Option<usize>,
    slow: Duration,
    put: AtomicUsize,
    /// `put` at the time of the last flush.
    flushed: AtomicUsize,
}

impl BlobSource for Landing {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.blobs.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.blobs.read(blob)
    }
}

impl BlobSink for Landing {
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        std::thread::sleep(self.slow);
        if self.space.is_some_and(|space| self.blobs.len() >= space) {
            return Err(Error::new(ErrorKind::InsufficientSpace, "the disk is full"));
        }
        self.blobs.put(blob, bytes)?;
        self.put.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        self.flushed.store(self.put.load(Ordering::SeqCst), Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn a_full_disk_ends_the_download_and_says_so() {
    let (receiver, publisher) = (Device::new(1), Device::new(2));
    let (store, refs) = blobs(1, 200);
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    let landing = Arc::new(Landing { space: Some(50), ..Landing::default() });
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    let start = Instant::now();
    let error = remote.prepare(&refs, &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InsufficientSpace);
    assert!(start.elapsed() < Duration::from_secs(3), "no point in trying further");
    let stored = landing.put.load(Ordering::SeqCst);
    assert!(stored >= 50);
    assert_eq!(landing.flushed.load(Ordering::SeqCst), stored, "what did fit is safe");
    // The publisher did nothing wrong.
    receiver.node.ping(publisher.id()).unwrap();
}

#[test]
fn a_slow_disk_is_not_the_peers_fault() {
    let receiver = Device::with(17, Settings { stall_timeout: Duration::from_millis(500), ..settings() });
    let publisher = Device::new(18);
    let (store, refs) = blobs(17, 4);
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    // Every blob takes longer than peers may be silent.
    let landing = Arc::new(Landing { slow: Duration::from_millis(800), ..Landing::default() });
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    remote.prepare(&refs, &OpContext::detached()).unwrap();
    assert_landed(&*landing, &refs);
}

#[test]
fn nothing_is_stored_after_a_cancelled_download_returned() {
    let (receiver, publisher) = (Device::new(3), Device::new(4));
    let (store, refs) = blobs(3, 1000);
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    for after in [1, 40, 100, 200, 300] {
        let landing = Arc::new(Landing { slow: Duration::from_millis(1), ..Landing::default() });
        let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
        let cancel = CancelToken::new();
        let ctx = OpContext::new(Arc::new(|_| {}), cancel.clone());
        let result = std::thread::scope(|scope| {
            let download = scope.spawn(|| remote.prepare(&refs, &ctx));
            // In the middle of storing something.
            while landing.put.load(Ordering::SeqCst) < after {
                std::thread::yield_now();
            }
            cancel.cancel();
            download.join().unwrap()
        });
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
        let safe = landing.flushed.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        assert!((after..refs.len()).contains(&safe));
        assert_eq!(landing.put.load(Ordering::SeqCst), safe, "everything in the store is safely stored");
        assert_eq!(remote.status().done_bytes, (safe * BLOB) as u64);
    }
}

/// Never finishes reading until told to.
struct Stuck {
    inner: Arc<MemoryBlobs>,
    released: Mutex<bool>,
    release: Condvar,
}

impl BlobSource for Stuck {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.inner.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        drop(self.release.wait_while(self.released.lock().unwrap(), |released| !*released).unwrap());
        self.inner.read(blob)
    }
}

#[test]
fn others_take_over_from_a_peer_that_hangs() {
    // The hanging peer alone would hold up the download for 30 seconds. Giving up
    // takes as long, or it would come before others may help after two seconds.
    let patience = Duration::from_secs(30);
    let receiver = Device::with(5, Settings { request_timeout: patience, stall_timeout: patience, ..settings() });
    let (hanging, healthy) = (Device::new(6), Device::new(7));
    let (store, refs) = blobs(5, 200);
    let collection = CollectionId::new();
    let stuck = Arc::new(Stuck { inner: store.clone(), released: Mutex::new(false), release: Condvar::new() });
    hanging.share(&receiver, collection, stuck.clone());
    healthy.share(&receiver, collection, store);
    let landing = Arc::new(MemoryBlobs::new());
    let remote = receiver.node.remote_blobs(collection, vec![hanging.id(), healthy.id()], landing.clone());
    let start = Instant::now();
    remote.prepare(&refs, &OpContext::detached()).unwrap();
    let elapsed = start.elapsed();
    *stuck.released.lock().unwrap() = true;
    stuck.release.notify_all();
    assert!(elapsed < Duration::from_secs(8), "{elapsed:?}");
    assert_landed(&*landing, &refs);
}

#[test]
fn refusing_peers_end_the_wait_at_once() {
    let receiver = Device::with(8, Settings { stall_timeout: Duration::from_secs(60), ..settings() });
    let (refusing, blocked) = (Device::new(9), Device::new(10));
    let (store, refs) = blobs(8, 4);
    let collection = CollectionId::new();
    refusing.share(&receiver, collection, store.clone());
    refusing.host.blocked.write().unwrap().insert(receiver.id());
    blocked.share(&receiver, collection, store);
    receiver.host.blocked.write().unwrap().insert(blocked.id());
    let peers = vec![refusing.id(), blocked.id()];
    let remote = receiver.node.remote_blobs(collection, peers, Arc::new(MemoryBlobs::new()));
    let start = Instant::now();
    let error = remote.prepare(&refs, &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingData);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
    assert_eq!(receiver.node.ping(blocked.id()).unwrap_err().kind(), ErrorKind::Unauthorized);
}

#[test]
fn stopping_the_node_ends_a_download() {
    let (receiver, publisher) =
        (Device::new(11), Device::with(12, Settings { upload_limit: Some(500_000), ..settings() }));
    let (store, refs) = blobs(11, 64);
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
    std::thread::scope(|scope| {
        let download = scope.spawn(|| remote.prepare(&refs, &OpContext::detached()));
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        receiver.node.stop();
        assert_eq!(download.join().unwrap().unwrap_err().kind(), ErrorKind::Network);
        assert!(start.elapsed() < Duration::from_secs(4));
    });
    assert_eq!(remote.prepare(&refs, &OpContext::detached()).unwrap_err().kind(), ErrorKind::Network);
}

/// A manifest of `chunks` random chunks in files of a thousand.
fn large_manifest(chunks: usize) -> Manifest {
    let hashes = random_bytes(1, chunks * 32);
    let chunks: Vec<ChunkRef> =
        hashes.as_chunks().0.iter().map(|hash| ChunkRef { hash: ContentHash(*hash), len: 65536 }).collect();
    let files = chunks.chunks(1000).enumerate().map(|(i, chunks)| FileEntry {
        path: format!("data/{i:05}.bin").parse().unwrap(),
        size: chunks.len() as u64 * 65536,
        hash: chunks[0].hash,
        attributes: FileAttributes::default(),
        chunks: chunks.to_vec(),
    });
    Manifest::new(ChunkingParams::default(), files.collect(), Vec::new()).unwrap()
}

#[test]
fn a_large_manifest_arrives_and_a_slow_one_can_be_cancelled() {
    let (receiver, publisher) = (Device::new(13), Device::new(14));
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, Arc::new(MemoryBlobs::new()));
    let manifest = large_manifest(100_000);
    let build = manifest.build_id();
    publisher.host.manifests.write().unwrap().insert((collection, build), encode_manifest(&manifest).unwrap());
    let last = Arc::new(AtomicU64::new(0));
    let seen = last.clone();
    let ctx =
        OpContext::new(Arc::new(move |p: Progress| seen.store(p.done_bytes, Ordering::Relaxed)), CancelToken::new());
    let received = receiver.node.fetch_manifest(publisher.id(), collection, build, &ctx).unwrap();
    assert!(received == manifest);
    assert!(last.load(Ordering::Relaxed) > 3_200_000);

    // 3.2 MB would take half a minute now, but a request only times out when it
    // stands still.
    publisher.node.set_limits(Some(100_000), None);
    let cancel = CancelToken::new();
    let ctx = OpContext::new(Arc::new(|_| {}), cancel.clone());
    std::thread::scope(|scope| {
        let fetch = scope.spawn(|| receiver.node.fetch_manifest(publisher.id(), collection, build, &ctx));
        std::thread::sleep(settings().request_timeout + Duration::from_millis(500));
        assert!(!fetch.is_finished());
        cancel.cancel();
        let start = Instant::now();
        assert_eq!(fetch.join().unwrap().unwrap_err().kind(), ErrorKind::Cancelled);
        assert!(start.elapsed() < Duration::from_secs(1));
    });
    receiver.node.ping(publisher.id()).unwrap();
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Holding {
    None,
    Good,
    /// Listed, but reading fails.
    Lost,
    /// Listed, but with different content.
    Wrong,
}

struct Unreliable {
    inner: Arc<MemoryBlobs>,
    lost: HashSet<BlobRef>,
    wrong: HashSet<BlobRef>,
    absent: HashSet<BlobRef>,
}

impl BlobSource for Unreliable {
    fn contains(&self, blob: &BlobRef) -> bool {
        !self.absent.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        if self.lost.contains(blob) {
            return Err(Error::new(ErrorKind::SourceChanged, "changed"));
        }
        let mut bytes = self.inner.read(blob)?;
        if self.wrong.contains(blob) {
            bytes[0] ^= 1;
        }
        Ok(bytes)
    }
}

#[test]
fn a_peer_that_lists_what_it_cannot_read_does_not_stall_for_ever() {
    let receiver = Device::with(15, Settings { stall_timeout: Duration::from_secs(1), ..settings() });
    let publisher = Device::new(16);
    let (store, refs) = blobs(15, 4);
    let collection = CollectionId::new();
    let source = Unreliable {
        inner: store,
        lost: refs[2..].iter().copied().collect(),
        wrong: HashSet::new(),
        absent: HashSet::new(),
    };
    publisher.share(&receiver, collection, Arc::new(source));
    let landing = Arc::new(MemoryBlobs::new());
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    let start = Instant::now();
    assert_eq!(remote.prepare(&refs, &OpContext::detached()).unwrap_err().kind(), ErrorKind::MissingData);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(landing.len(), 2);
}

/// The parts that are the same for every case, because starting takes a while.
struct Scene {
    receiver: Device,
    peers: Vec<Device>,
}

fn scene() -> Scene {
    let receiver =
        Device::with(20, Settings { stall_timeout: Duration::from_secs(1), ban_after: u32::MAX, ..settings() });
    Scene { receiver, peers: (21..24).map(Device::new).collect() }
}

/// Whatever each peer has, lacks, lost or lies about: a download ends with
/// every blob that a peer which never lies can deliver, and with nothing wrong.
#[test]
fn any_mix_of_peers_delivers_what_can_be_had() {
    let scene = scene();
    let copy = prop_oneof![3 => Just(Holding::None), 5 => Just(Holding::Good), 1 => Just(Holding::Lost)];
    let honest = prop::collection::vec(copy, 60);
    let liar = prop::collection::vec(prop_oneof![9 => Just(Holding::Good), 1 => Just(Holding::Wrong)], 60);
    let peer = prop_oneof![4 => honest, 1 => liar];
    let content = prop::collection::vec((any::<bool>(), 1usize..150_000), 1..60);
    let config = ProptestConfig { cases: 8, max_shrink_iters: 0, failure_persistence: None, ..Default::default() };
    proptest!(config, |(content in content, peers in prop::collection::vec(peer, 3), seed in 0u64..1 << 32)| {
        let store = Arc::new(MemoryBlobs::new());
        let refs: Vec<BlobRef> = content
            .iter()
            .enumerate()
            .map(|(i, &(plain, size))| {
                let mut bytes = if plain { vec![7; size] } else { random_bytes(seed + i as u64, size) };
                let stamp = (i as u64).to_le_bytes();
                let stamped = size.min(8);
                bytes[..stamped].copy_from_slice(&stamp[..stamped]);
                store.insert(bytes)
            })
            .collect();
        let collection = CollectionId::new();
        let mut deliverable = HashSet::new();
        for (device, copies) in scene.peers.iter().zip(&peers) {
            let with = |kind| refs.iter().zip(copies).filter(move |(_, c)| **c == kind).map(|(b, _)| *b);
            let source = Unreliable {
                inner: store.clone(),
                lost: with(Holding::Lost).collect(),
                wrong: with(Holding::Wrong).collect(),
                absent: with(Holding::None).collect(),
            };
            if source.wrong.is_empty() {
                let bad: HashSet<BlobRef> = source.lost.union(&source.absent).copied().collect();
                deliverable.extend(refs.iter().copied().filter(|b| !bad.contains(b)));
            }
            device.share(&scene.receiver, collection, Arc::new(source));
        }
        let landing = Arc::new(Landing::default());
        let ids: Vec<DeviceId> = scene.peers.iter().map(Device::id).collect();
        let remote = scene.receiver.node.remote_blobs(collection, ids, landing.clone());
        let result = remote.prepare(&refs, &OpContext::detached());
        for blob in &refs {
            prop_assert!(landing.contains(blob) || !deliverable.contains(blob), "a deliverable blob is missing");
            if landing.contains(blob) {
                prop_assert_eq!(ContentHash::of(&landing.read(blob).unwrap()), blob.hash);
            }
        }
        let all = refs.iter().all(|blob| landing.contains(blob));
        prop_assert_eq!(result.map_err(|e| e.kind()), if all { Ok(()) } else { Err(ErrorKind::MissingData) });
        prop_assert_eq!(landing.flushed.load(Ordering::SeqCst), landing.put.load(Ordering::SeqCst));
    });
}

/// Notes in which order blobs are read.
struct Disk {
    inner: Arc<MemoryBlobs>,
    order: Mutex<Vec<BlobRef>>,
    busy: AtomicBool,
}

impl BlobSource for Disk {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.inner.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        assert!(!self.busy.swap(true, Ordering::SeqCst), "two reads at once");
        self.order.lock().unwrap().push(*blob);
        let bytes = self.inner.read(blob);
        self.busy.store(false, Ordering::SeqCst);
        bytes
    }
}

#[test]
fn a_hard_disk_is_read_sequentially() {
    let publisher = Device::with(30, Settings { upload_readers: 1, ..settings() });
    let receivers = [Device::new(31), Device::new(32)];
    let (store, refs) = blobs(30, 1000);
    let collection = CollectionId::new();
    let disk = Arc::new(Disk { inner: store, order: Mutex::default(), busy: AtomicBool::new(false) });
    for receiver in &receivers {
        publisher.share(receiver, collection, disk.clone());
    }
    std::thread::scope(|scope| {
        for receiver in &receivers {
            let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
            let refs = &refs;
            scope.spawn(move || remote.prepare(refs, &OpContext::detached()).unwrap());
        }
    });
    let place: std::collections::HashMap<_, _> = refs.iter().enumerate().map(|(i, b)| (*b, i)).collect();
    let order: Vec<usize> = disk.order.lock().unwrap().iter().map(|b| place[b]).collect();
    let seeks = order.windows(2).filter(|w| w[1] != w[0] + 1).count();
    println!("{} reads, {seeks} seeks", order.len());
    assert!(seeks * 16 <= order.len(), "{seeks} seeks in {} reads", order.len());
}
