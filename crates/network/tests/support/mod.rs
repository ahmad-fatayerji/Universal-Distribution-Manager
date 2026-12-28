//! Nodes on the loopback interface with relays and public lookup off.
//!
//! Each test file uses part of this.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use udm_core::testkit::random_bytes;
use udm_core::{BlobRef, BlobSource, BuildId, CollectionId, DeviceId, Error, ErrorKind, MemoryBlobs, Result};
use udm_network::{CollectionOffer, Event, Host, Node, Relays, Settings};

pub const INVITATION: &[u8] = b"let me in";
/// A request that the other side cannot make sense of.
pub const UNKNOWN: &[u8] = b"what is new?";
pub const BLOB: usize = 64 * 1024;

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
        connect_timeout: Duration::from_secs(3),
        request_timeout: Duration::from_secs(3),
        stall_timeout: Duration::from_secs(2),
        ..Settings::default()
    }
}

pub struct Device {
    pub node: Node,
    pub host: Arc<TestHost>,
}

impl Device {
    pub fn new(seed: u64) -> Self {
        Self::with(seed, settings())
    }

    pub fn with(seed: u64, settings: Settings) -> Self {
        let secret = random_bytes(seed, 32).try_into().unwrap();
        let host = Arc::new(TestHost::default());
        let node = Node::start(secret, settings, host.clone()).unwrap();
        Self { node, host }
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
