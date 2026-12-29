//! Nodes on the loopback interface with relays and public lookup off.
//!
//! The computer that runs the tests may be so busy that nothing moves for
//! seconds. Nodes are therefore patient unless a test is about giving up, and
//! what must happen first is waited for. How a download counts the time it
//! stands still is tested in virtual time, in `stall.rs`.
//!
//! Each test file uses part of this.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use udm_core::testkit::random_bytes;
use udm_core::{BlobRef, BlobSource, BuildId, CollectionId, DeviceId, Error, ErrorKind, MemoryBlobs, Result};
use udm_network::{CollectionOffer, Event, Host, Node, Relays, Settings};

pub const INVITATION: &[u8] = b"let me in";
/// A request that the other side cannot make sense of.
pub const UNKNOWN: &[u8] = b"what is new?";
pub const BLOB: usize = 64 * 1024;
/// Longer than any test runs.
pub const FOR_EVER: Duration = Duration::from_secs(3600);
/// A test that is not done by then hangs.
const LONGEST_TEST: Duration = Duration::from_secs(300);

#[derive(Default)]
pub struct TestHost {
    pub blocked: RwLock<HashSet<DeviceId>>,
    pub known: RwLock<HashSet<DeviceId>>,
    pub allowed: RwLock<HashSet<(DeviceId, CollectionId)>>,
    pub sources: RwLock<HashMap<CollectionId, Arc<dyn BlobSource>>>,
    pub manifests: RwLock<HashMap<(CollectionId, BuildId), Vec<u8>>>,
    pub offered: RwLock<Vec<CollectionOffer>>,
    pub events: RwLock<Vec<Event>>,
}

impl Host for TestHost {
    fn is_blocked(&self, device: &DeviceId) -> bool {
        self.blocked.read().unwrap().contains(device)
    }
    fn is_known(&self, device: &DeviceId) -> bool {
        self.known.read().unwrap().contains(device)
    }
    fn authorize(&self, device: &DeviceId, collection: CollectionId) -> bool {
        self.allowed.read().unwrap().contains(&(*device, collection))
    }
    fn offers(&self, _: &DeviceId) -> Vec<CollectionOffer> {
        self.offered.read().unwrap().clone()
    }
    fn manifest(&self, _: &DeviceId, collection: CollectionId, build: BuildId) -> Result<Option<Vec<u8>>> {
        Ok(self.manifests.read().unwrap().get(&(collection, build)).cloned())
    }
    fn blobs(&self, _: &DeviceId, collection: CollectionId) -> Option<Arc<dyn BlobSource>> {
        self.sources.read().unwrap().get(&collection).cloned()
    }
    fn sync(&self, _: &DeviceId, request: &[u8]) -> Result<Vec<u8>> {
        match request {
            UNKNOWN => Err(Error::malformed("a question nobody knows")),
            known => Ok(known.iter().rev().copied().collect()),
        }
    }
    fn accept_invitation(&self, device: &DeviceId, invitation: &[u8]) -> Result<Vec<u8>> {
        if invitation != INVITATION {
            return Err(Error::new(ErrorKind::Unauthorized, "wrong invitation"));
        }
        self.known.write().unwrap().insert(*device);
        Ok(b"welcome".to_vec())
    }
    fn event(&self, event: Event) {
        self.events.write().unwrap().push(event);
    }
}

pub fn settings() -> Settings {
    Settings {
        relays: Relays::Disabled,
        public_discovery: false,
        bind: Some("127.0.0.1:0".parse().unwrap()),
        stall_timeout: FOR_EVER,
        ..Settings::default()
    }
}

/// Gives up soon. For downloads that cannot succeed: being too slow for this
/// only makes them end the same way for another reason.
pub fn hasty() -> Settings {
    Settings { stall_timeout: Duration::from_secs(1), ..settings() }
}

pub struct Device {
    pub node: Node,
    pub host: Arc<TestHost>,
    /// Dropped with the device, which tells the guard that the test went on.
    _guard: Sender<()>,
}

/// Ends the whole program when a test still uses a device after so long, since
/// a thread that hangs cannot be ended.
fn guard() -> Sender<()> {
    let (guard, dropped) = channel();
    let test = std::thread::current().name().unwrap_or("a test").to_owned();
    std::thread::spawn(move || {
        if dropped.recv_timeout(LONGEST_TEST) == Err(RecvTimeoutError::Timeout) {
            // Not with `eprintln`, whose output is kept for the end of the test.
            let _ = writeln!(std::io::stderr(), "{test} hangs: not done after {LONGEST_TEST:?}");
            std::process::exit(101);
        }
    });
    guard
}

impl Device {
    pub fn new(seed: u64) -> Self {
        Self::with(seed, settings())
    }

    pub fn with(seed: u64, settings: Settings) -> Self {
        let secret = random_bytes(seed, 32).try_into().unwrap();
        let host = Arc::new(TestHost::default());
        let node = Node::start(secret, settings, host.clone()).unwrap();
        Self { node, host, _guard: guard() }
    }

    pub fn id(&self) -> DeviceId {
        self.node.id()
    }

    /// Makes `peer` able to find this device and lets it download `collection`.
    pub fn share(&self, peer: &Device, collection: CollectionId, source: Arc<dyn BlobSource>) {
        self.host.known.write().unwrap().insert(peer.id());
        self.host.allowed.write().unwrap().insert((peer.id(), collection));
        self.host.sources.write().unwrap().insert(collection, source);
        peer.node.add_address(self.id(), &self.node.address_hints()).unwrap();
    }
}

/// `count` incompressible blobs, and their references in order.
pub fn blobs(seed: u64, count: usize) -> (Arc<MemoryBlobs>, Vec<BlobRef>) {
    let store = Arc::new(MemoryBlobs::new());
    let refs = (0..count).map(|i| store.insert(random_bytes(seed * 100_000 + i as u64, BLOB))).collect();
    (store, refs)
}

pub fn assert_landed(store: &dyn BlobSource, refs: &[BlobRef]) {
    for blob in refs {
        store.read(blob).unwrap();
    }
}

/// Serves only some blobs of another source, optionally with wrong content.
pub struct Partial {
    pub inner: Arc<MemoryBlobs>,
    pub only: Option<HashSet<BlobRef>>,
    pub lie: bool,
    pub reads: AtomicUsize,
}

impl Partial {
    pub fn new(inner: Arc<MemoryBlobs>) -> Self {
        Self { inner, only: None, lie: false, reads: AtomicUsize::new(0) }
    }
}

impl BlobSource for Partial {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.only.as_ref().is_none_or(|only| only.contains(blob)) && self.inner.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        if !self.contains(blob) {
            return Err(Error::new(ErrorKind::MissingData, "not held"));
        }
        if self.lie {
            return Ok(vec![0x5a; blob.len as usize]);
        }
        self.inner.read(blob)
    }
}
