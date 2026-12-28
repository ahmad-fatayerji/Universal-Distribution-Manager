//! Getting data from other devices: whom to ask, their file lists, and the
//! downloads themselves.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;

use udm_api::PeerRef;
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, Manifest, OpContext, Result};
use udm_network::{LandingStore, RemoteBlobs};
use udm_storage::VersionEvent;

use super::node::{self, Running};
use super::{exchange, facts, social};
use crate::jobs::JobContext;
use crate::{Inner, items, now_unix, versions};

/// Devices contacted at the same time.
const AT_ONCE: usize = 16;

/// Stores a file list that came from another device, unless the item is gone.
pub(super) fn store_list(engine: &Inner, id: CollectionId, list: &Manifest) -> Result<()> {
    engine.db.batch(|| {
        if engine.db.collection(id)?.is_none() {
            return Ok(());
        }
        let build = engine.db.put_manifest(list)?;
        engine.db.record_version(id, build, VersionEvent::Seen, now_unix())
    })?;
    engine.versions.forget_item(id);
    Ok(())
}

/// Does `work` for every device, several at a time, and waits.
fn for_each(devices: &[DeviceId], work: impl Fn(DeviceId) + Sync) {
    for some in devices.chunks(AT_ONCE) {
        thread::scope(|scope| {
            for &device in some {
                let work = &work;
                scope.spawn(move || work(device));
            }
        });
    }
}

/// The node, when sharing is on. An app that does not stay open has not been in
/// contact with anyone, so it asks everybody for news once.
pub(super) fn online(engine: &Inner) -> Result<Option<Arc<Running>>> {
    let Some(engine) = engine.sharing.engine() else { return Ok(None) };
    if !engine.settings()?.sharing_enabled {
        return Ok(None);
    }
    let running = node::start(&engine)?;
    if !engine.config.background && !engine.sharing.caught_up.swap(true, Ordering::AcqRel) {
        let contacts: Vec<DeviceId> = facts(&engine)?.contacts().into_iter().collect();
        for_each(&contacts, |device| {
            let asked = exchange::refresh(&engine, &running, device);
            if let Err(error) = asked.and_then(|()| social::send(&engine, &running, device)) {
                tracing::debug!(%error, "a device could not be reached");
            }
        });
    }
    Ok(Some(running))
}

/// The same where what is on this device may be enough without it.
pub(super) fn online_if_possible(engine: &Inner) -> Option<Arc<Running>> {
    online(engine).unwrap_or_else(|error| {
        tracing::warn!(%error, "other devices cannot be asked");
        None
    })
}

pub(super) fn sources(engine: &Inner, id: CollectionId, build: BuildId) -> Result<Vec<PeerRef>> {
    let running = online_if_possible(engine);
    let mut offers = versions::offers(engine, id)?;
    offers.sort_by_key(|(offered, _)| *offered != build);
    let mut seen = BTreeSet::new();
    let devices: Vec<DeviceId> = offers
        .iter()
        .flat_map(|(_, devices)| devices)
        .map(|offer| offer.device)
        .filter(|device| seen.insert(*device))
        .collect();
    if let Some(running) = &running {
        let away = |device: &DeviceId| !node::is_connected(running, *device);
        let absent: Vec<DeviceId> = devices.iter().copied().filter(away).collect();
        // While some are there, the others are not waited for.
        if absent.len() == devices.len() {
            for_each(&absent, |device| {
                if let Err(error) = running.node.connect(device) {
                    tracing::debug!(%error, "a device could not be reached");
                }
            });
        }
    }
    let mut cache = HashMap::new();
    devices.into_iter().map(|device| versions::peer(engine, &mut cache, device)).collect()
}

pub(super) fn fetch_manifest(
    engine: &Inner,
    id: CollectionId,
    build: BuildId,
    ctx: &OpContext,
) -> Result<Arc<Manifest>> {
    let chunking = match items::lookup(engine, id)? {
        Some(item) => Some(item.installation.chunking),
        None => super::book(engine).read(|records| records.terms.get(&id).map(|terms| terms.chunking))?,
    };
    if let Some(stored) = engine.db.manifest(build, chunking)? {
        return Ok(Arc::new(stored));
    }
    let offering: BTreeSet<DeviceId> = versions::offers(engine, id)?
        .into_iter()
        .filter(|(offered, _)| *offered == build)
        .flat_map(|(_, devices)| devices)
        .map(|offer| offer.device)
        .collect();
    let mut failure = Error::new(ErrorKind::MissingData, "nobody who has this version can be reached");
    if let Some(running) = online_if_possible(engine) {
        for device in offering {
            ctx.check()?;
            match running.node.fetch_manifest(device, id, build, ctx) {
                Ok(list) => {
                    store_list(engine, id, &list)?;
                    return Ok(Arc::new(list));
                }
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(error) => failure = error,
            }
        }
    }
    Err(failure)
}

pub(super) fn download(
    engine: &Inner,
    id: CollectionId,
    peers: &[DeviceId],
    landing: Arc<dyn LandingStore>,
    job: &JobContext,
) -> Result<Arc<RemoteBlobs>> {
    let running = online(engine)?
        .ok_or_else(|| Error::new(ErrorKind::NotPossible, "sharing is switched off; turn it on in Settings"))?;
    let remote = Arc::new(running.node.remote_blobs(id, peers.to_vec(), landing));
    job.pause.bind(remote.pause_token());
    let counted = remote.clone();
    job.count_peers(Arc::new(move || counted.status().active_peers as u32));
    Ok(remote)
}
