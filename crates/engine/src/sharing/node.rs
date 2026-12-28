//! The network node: started when sharing needs it, stopped with it, and the
//! engine's side of what peers ask.
//!
//! The lock of [`Online`] guards only the handle; starting happens under it so
//! that there is never a second node, and nothing else is taken meanwhile except
//! what reading the settings and records needs. Whether there should be a node
//! at all is looked up under it, too: whoever switches sharing off or closes the
//! engine says so first and stops the node then, so none can slip through.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use udm_api::{ConnectionState as Reach, Presence, Settings};
use udm_core::{BlobSource, BuildId, CollectionId, DeviceId, Error, ErrorKind, Result};
use udm_network::{CollectionOffer, ConnectionState, Event, Host, Node, Relays};

use super::facts::Facts;
use super::worker::{self, Task};
use super::{book, exchange, facts, friends, identity, serve};
use crate::Inner;

/// A relay that has not answered for this long after the start is not likely to.
const PATIENCE: Duration = Duration::from_secs(15);

type Routes = (Relays, bool, bool);

pub(super) struct Running {
    pub node: Node,
    /// What the node was started with, to tell whether it has to start again.
    routes: Routes,
    started: Instant,
    /// What the user was last told about how far this device reaches.
    shown: Mutex<Reach>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

impl Running {
    /// How this device can be reached at the moment.
    pub(super) fn reach(&self) -> Reach {
        if self.routes.0 == Relays::Disabled {
            Reach::LocalOnly
        } else if self.node.has_relay() {
            Reach::Online
        } else if self.started.elapsed() < PATIENCE {
            Reach::Connecting
        } else {
            Reach::LocalOnly
        }
    }

    /// Tells the user if that has changed.
    pub(super) fn watch_reach(&self, engine: &Inner) {
        let now = self.reach();
        if std::mem::replace(&mut *self.shown.lock(), now) != now {
            engine.emit(udm_api::Event::SharingChanged);
        }
    }
}

#[derive(Default)]
pub(super) struct Online(Mutex<Option<Arc<Running>>>);

pub(super) fn running(engine: &Inner) -> Option<Arc<Running>> {
    engine.sharing.online.0.lock().clone()
}

pub(super) fn network_settings(engine: &Inner, settings: &Settings) -> udm_network::Settings {
    let relays = match (settings.use_relays, &settings.custom_relay) {
        (false, _) => Relays::Disabled,
        (true, Some(address)) => Relays::Custom(address.clone()),
        (true, None) => Relays::Default,
    };
    // Public lookup is what lets others find this device across the internet,
    // which the user turns off together with the relays.
    let derived = udm_network::Settings {
        public_discovery: settings.use_relays,
        local_discovery: true,
        relays,
        ..udm_network::Settings::default()
    };
    let base = engine.config.network.clone().unwrap_or(derived);
    udm_network::Settings {
        local_discovery: base.local_discovery && settings.local_network_discovery,
        upload_limit: settings.upload_limit,
        download_limit: settings.download_limit,
        ..base
    }
}

/// What of the settings a running node cannot change.
fn routes(network: &udm_network::Settings) -> Routes {
    (network.relays.clone(), network.public_discovery, network.local_discovery)
}

/// The running node, started now if there is none.
/// [`ErrorKind::NotPossible`] while sharing is off.
pub(super) fn start(engine: &Arc<Inner>) -> Result<Arc<Running>> {
    let wanted = || {
        let settings = engine.settings()?;
        if engine.closed.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        if !settings.sharing_enabled {
            return Err(Error::new(ErrorKind::NotPossible, "sharing is switched off; turn it on in Settings"));
        }
        Ok(settings)
    };
    if let Some(running) = running(engine) {
        return Ok(running);
    }
    // There is no identity before sharing is wanted.
    wanted()?;
    let identity = identity(engine)?;
    let mut online = engine.sharing.online.0.lock();
    if let Some(running) = online.as_ref() {
        return Ok(running.clone());
    }
    let settings = wanted()?;
    let (hints, port) = book(engine).read(|records| (records.hints.clone(), records.port))?;
    let network = udm_network::Settings { port, ..network_settings(engine, &settings) };
    let routes = routes(&network);
    let host = Arc::new(Port::new(engine));
    let node = Node::start(*identity.secret_bytes_for_network_endpoint(), network, host)?;
    if node.port() != port {
        book(engine).change(|records| records.port = node.port())?;
    }
    for (device, hints) in &hints {
        // Only a place to try; a bad one is no reason to stay offline.
        if let Err(error) = node.add_address(*device, hints) {
            tracing::debug!(%error, "a stored address cannot be used");
        }
    }
    let running = Arc::new(Running {
        node,
        routes,
        started: Instant::now(),
        shown: Mutex::new(Reach::Off),
        workers: Mutex::default(),
    });
    *running.workers.lock() = worker::spawn(engine, &running)?;
    *online = Some(running.clone());
    Ok(running)
}

/// Whether there is a connection to this device.
pub(super) fn is_connected(running: &Running, device: DeviceId) -> bool {
    running.node.connection_state(device) != ConnectionState::Offline
}

/// Closes every connection and ends the workers.
pub(super) fn stop(engine: &Inner) {
    let taken = engine.sharing.online.0.lock().take();
    let Some(running) = taken else { return };
    engine.sharing.queue.close();
    // First, so that a worker that is waiting for a peer gives up.
    running.node.stop();
    let workers = std::mem::take(&mut *running.workers.lock());
    for worker in workers {
        if worker.thread().id() != std::thread::current().id() {
            _ = worker.join();
        }
    }
}

/// Applies changed settings to a running node.
pub(super) fn apply_settings(engine: &Arc<Inner>, settings: &Settings) -> Result<()> {
    let Some(running) = running(engine) else { return Ok(()) };
    let network = network_settings(engine, settings);
    if running.routes != routes(&network) {
        stop(engine);
        start(engine)?;
        return Ok(());
    }
    running.node.set_limits(network.upload_limit, network.download_limit);
    Ok(())
}

pub(super) fn presence(engine: &Inner, device: DeviceId) -> Presence {
    match running(engine).map(|running| running.node.connection_state(device)) {
        Some(ConnectionState::Direct) => Presence::Direct,
        Some(ConnectionState::Relayed) => Presence::Relayed,
        Some(ConnectionState::Offline) | None => Presence::Offline,
    }
}

pub(super) fn disconnect(engine: &Inner, device: DeviceId) {
    if let Some(running) = running(engine) {
        running.node.disconnect(device);
    }
}

pub(super) fn add_address(engine: &Inner, device: DeviceId, hints: &[u8]) {
    if let Some(running) = running(engine)
        && let Err(error) = running.node.add_address(device, hints)
    {
        tracing::debug!(%error, "another device gave an address that cannot be used");
    }
}

/// What peers ask of this device. Holds the engine weakly: the node is part of
/// the engine.
pub(super) struct Port {
    engine: Weak<Inner>,
}

impl Port {
    pub(super) fn new(engine: &Arc<Inner>) -> Self {
        Self { engine: Arc::downgrade(engine) }
    }

    fn engine(&self) -> Result<Arc<Inner>> {
        self.engine.upgrade().filter(|engine| !engine.closed.load(Ordering::Acquire)).ok_or(Error::Cancelled)
    }

    /// Who is who, also while the engine is closing: a friend that is treated as
    /// a stranger or as blocked then would drop everything offered to it.
    fn facts(&self) -> Result<Arc<Facts>> {
        let engine = self.engine.upgrade().ok_or(Error::Cancelled)?;
        facts(&engine)
    }
}

impl Host for Port {
    fn is_blocked(&self, device: &DeviceId) -> bool {
        // Without the facts nobody gets in.
        self.facts().map_or(true, |facts| facts.blocked.contains(device))
    }

    fn is_known(&self, device: &DeviceId) -> bool {
        self.facts().is_ok_and(|facts| facts.is_known(*device))
    }

    fn authorize(&self, device: &DeviceId, collection: CollectionId) -> bool {
        let Ok(engine) = self.engine() else { return false };
        let allowed = facts(&engine).is_ok_and(|facts| facts.may_download(*device, collection));
        if allowed {
            engine.sharing.serving.asked(collection, *device);
        }
        allowed
    }

    fn offers(&self, device: &DeviceId) -> Vec<CollectionOffer> {
        let offers = self.engine().and_then(|engine| serve::offers(&engine, *device));
        offers.unwrap_or_else(|error| {
            tracing::warn!(%error, "could not say what is offered");
            Vec::new()
        })
    }

    fn manifest(&self, collection: CollectionId, build: BuildId) -> Result<Option<Vec<u8>>> {
        let engine = self.engine()?;
        serve::manifest(&engine, collection, build)
    }

    fn blobs(&self, collection: CollectionId) -> Option<Arc<dyn BlobSource>> {
        let engine = self.engine().ok()?;
        serve::blobs(&engine, collection).unwrap_or_else(|error| {
            tracing::warn!(%error, "could not serve an item");
            None
        })
    }

    fn sync(&self, device: &DeviceId, request: &[u8]) -> Result<Vec<u8>> {
        exchange::answer(&self.engine()?, *device, request)
    }

    fn accept_invitation(&self, device: &DeviceId, invitation: &[u8]) -> Result<Vec<u8>> {
        let engine = self.engine()?;
        friends::admit(&engine, *device, invitation)
    }

    fn event(&self, event: Event) {
        let Ok(engine) = self.engine() else { return };
        match event {
            Event::Connected(device) => engine.sharing.queue.push(Task::Connected(device)),
            Event::Disconnected(device) => engine.sharing.queue.push(Task::Disconnected(device)),
            Event::Refused(_) => tracing::warn!("a device sent invalid data and is refused for a while"),
            // The answer of a request made by a worker, which takes it in.
            Event::OffersReceived(..) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestEngine;

    #[test]
    fn devices_nearby_are_looked_for_only_if_the_setting_says_so() {
        let t = TestEngine::with(|config| config.network = None);
        let mut settings = Settings::default();
        assert!(network_settings(t.inner(), &settings).local_discovery);
        let on = routes(&network_settings(t.inner(), &settings));
        settings.local_network_discovery = false;
        let off = network_settings(t.inner(), &settings);
        assert!(!off.local_discovery);
        assert!(on != routes(&off), "a running connection starts again");
    }
}
