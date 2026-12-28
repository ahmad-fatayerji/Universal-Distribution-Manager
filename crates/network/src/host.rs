//! What the engine decides and supplies.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use udm_core::release::SignedBytes;
use udm_core::{BlobSource, BuildId, CollectionId, DeviceId, Result, VersionClaim};

/// One version a device can provide.
///
/// Everything in it is a claim by the sender. Received claims are already
/// marked with the sender as contributor and can never be "official"; only the
/// engine can conclude that, by checking the signed release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildOffer {
    pub build: BuildId,
    pub total_size: u64,
    pub file_count: u64,
    pub claims: Vec<VersionClaim>,
    pub release: Option<SignedBytes>,
}

/// The versions of one collection a device can provide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionOffer {
    pub collection: CollectionId,
    pub builds: Vec<BuildOffer>,
}

/// Things worth telling the engine about. Delivered in order on one thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connected(DeviceId),
    Disconnected(DeviceId),
    /// The answer to [`crate::Node::offers`].
    OffersReceived(DeviceId, Vec<CollectionOffer>),
    /// The device sent invalid data repeatedly and is refused for a while.
    Refused(DeviceId),
}

/// The engine's side of the network. Every method may block (database, disk);
/// all are called from worker threads, concurrently.
///
/// The defaults deny everything and offer nothing.
pub trait Host: Send + Sync + 'static {
    /// Blocked devices cannot connect at all.
    fn is_blocked(&self, device: &DeviceId) -> bool {
        let _ = device;
        false
    }

    /// Unknown devices can only present an invitation and ping.
    fn is_known(&self, device: &DeviceId) -> bool {
        let _ = device;
        false
    }

    /// Whether `device` may receive content of `collection` right now. Asked
    /// again for every request.
    fn authorize(&self, device: &DeviceId, collection: CollectionId) -> bool {
        let _ = (device, collection);
        false
    }

    /// The versions available here. Collections the device is not authorised
    /// for are removed before anything is sent.
    fn offers(&self, device: &DeviceId) -> Vec<CollectionOffer> {
        let _ = device;
        Vec::new()
    }

    /// The manifest of a build of this collection, as produced by
    /// `udm_core::codec::encode_manifest`.
    fn manifest(&self, collection: CollectionId, build: BuildId) -> Result<Option<Vec<u8>>> {
        let _ = (collection, build);
        Ok(None)
    }

    /// Local content of `collection`, **and of nothing else**: whatever this
    /// source holds can be fetched by every device authorised for the
    /// collection. Its `read` must verify what it returns, so that files that
    /// changed on disk are reported as missing instead of being sent.
    fn blobs(&self, collection: CollectionId) -> Option<Arc<dyn BlobSource>> {
        let _ = collection;
        None
    }

    /// [`Host::manifest`] where what there is depends on who asks.
    fn manifest_for(&self, device: &DeviceId, collection: CollectionId, build: BuildId) -> Result<Option<Vec<u8>>> {
        let _ = device;
        self.manifest(collection, build)
    }

    /// [`Host::blobs`] where what may be had depends on who asks.
    fn blobs_for(&self, device: &DeviceId, collection: CollectionId) -> Option<Arc<dyn BlobSource>> {
        let _ = device;
        self.blobs(collection)
    }

    /// Answers an opaque group-log or metadata exchange from a known device.
    fn sync(&self, device: &DeviceId, request: &[u8]) -> Result<Vec<u8>> {
        let _ = (device, request);
        Ok(Vec::new())
    }

    /// Checks an invitation presented by a device, known or not. An error
    /// refuses it and counts against the device.
    fn accept_invitation(&self, device: &DeviceId, invitation: &[u8]) -> Result<Vec<u8>> {
        let _ = (device, invitation);
        Err(udm_core::Error::new(udm_core::ErrorKind::Unauthorized, "invitations are not accepted"))
    }

    fn event(&self, event: Event) {
        let _ = event;
    }
}
