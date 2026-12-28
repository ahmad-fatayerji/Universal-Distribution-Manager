//! The state all network tasks share: who we are connected to and how the
//! devices we met behave.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use iroh::endpoint::{Connection, ConnectionError, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use parking_lot::{Mutex, MutexGuard};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;
use udm_core::{DeviceId, Error, ErrorKind, Result};

use crate::host::{Event, Host};
use crate::rate::RateLimiter;
use crate::wire::{self, Request, Response, network};
use crate::{ConnectionState, Settings, server};

/// Streams a known peer may have open towards us.
pub(crate) const PEER_STREAMS: u32 = 32;
/// Data a known peer may have in flight towards us on one connection.
pub(crate) const RECEIVE_WINDOW: u32 = 16 * 1024 * 1024;
/// The least a download allows, and what it allows per microsecond of latency:
/// enough to fill 10 Gbit/s.
const MIN_DOWNLOAD_WINDOW: u64 = 1024 * 1024;
const WINDOW_PER_MICROSECOND: u64 = 1250;
/// The same for a device that is not known yet.
const GUEST_STREAMS: u32 = 2;
const GUEST_WINDOW: u32 = 256 * 1024;
/// How long a device may stay connected without becoming known.
const GUEST_PATIENCE: Duration = Duration::from_secs(120);
/// Connections of devices that are not known, so that they cannot crowd out
/// the others.
const MAX_GUESTS: usize = 16;
/// Incoming connections altogether, and those that are still being set up.
const MAX_CONNECTIONS: usize = 256;
/// Incoming connections from one device.
const MAX_PEER_CONNECTIONS: usize = 8;
/// Remembered devices beyond which idle ones are forgotten.
const MAX_REMEMBERED: usize = 4096;

/// Memory for answering requests, in KiB: across all devices, and the share a
/// single one can occupy by asking for much and reading slowly.
pub(crate) const SERVE_KIB: u32 = 128 * 1024;
pub(crate) const PEER_SERVE_KIB: u32 = SERVE_KIB / 4;
/// Manifests being sent at once. Each is held in memory as a whole.
const MAX_MANIFESTS: usize = 4;

/// Reasons for closing a connection, as the other side sees them.
const CLOSE_DONE: VarInt = VarInt::from_u32(0);
const CLOSE_REFUSED: VarInt = VarInt::from_u32(1);
const CLOSE_BUSY: VarInt = VarInt::from_u32(2);

/// What a device may use of us, over all its connections.
pub(crate) struct Share {
    pub(crate) memory: Arc<Semaphore>,
    pub(crate) manifests: Semaphore,
}

impl Default for Share {
    fn default() -> Self {
        Self { memory: Arc::new(Semaphore::new(PEER_SERVE_KIB as usize)), manifests: Semaphore::new(1) }
    }
}

/// One live connection.
pub(crate) struct Link {
    pub(crate) device: DeviceId,
    pub(crate) connection: Connection,
    pub(crate) share: Arc<Share>,
    /// Opened by us only to make a download faster.
    extra: bool,
    /// The place of a device that is not known, given up once it is.
    guest: Mutex<Option<OwnedSemaphorePermit>>,
    /// Shortest round trip seen, in microseconds.
    latency: AtomicU64,
    window: AtomicU64,
}

impl Link {
    /// Sizes the receive window for a download. All connections share one
    /// receive buffer of a few MiB in the operating system. On a local network
    /// large windows only let several senders overrun it whenever this computer
    /// is busy, and every overrun halves their speed.
    pub(crate) fn tune(&self) {
        let paths = self.connection.paths();
        let Some(round_trip) = paths.iter().find(|p| p.is_selected()).map(|p| p.rtt()) else { return };
        let now = round_trip.as_micros().min(1_000_000) as u64;
        let best = self.latency.fetch_min(now, Ordering::Relaxed).min(now);
        let window = (best * WINDOW_PER_MICROSECOND).clamp(MIN_DOWNLOAD_WINDOW, u64::from(RECEIVE_WINDOW));
        if self.window.swap(window, Ordering::Relaxed) != window {
            self.connection.set_receive_window(VarInt::from_u32(window as u32));
        }
    }

    /// About how many bytes per second the connection carries, judging by what
    /// may be under way at once.
    pub(crate) fn speed(&self) -> u64 {
        let paths = self.connection.paths();
        paths.iter().find(|p| p.is_selected()).map_or(u64::MAX, |path| {
            let window = path.stats().cwnd;
            window.saturating_mul(1_000_000) / path.rtt().as_micros().clamp(1, 60_000_000) as u64
        })
    }

    fn is_guest(&self) -> bool {
        self.guest.lock().is_some()
    }

    /// Lifts the restrictions of a device that turned out to be known.
    pub(crate) fn welcome(&self) {
        if self.guest.lock().take().is_some() {
            self.connection.set_max_concurrent_bi_streams(VarInt::from_u32(PEER_STREAMS));
            self.connection.set_receive_window(VarInt::from_u32(RECEIVE_WINDOW));
        }
    }

    pub(crate) fn refuse(&self) {
        self.connection.close(CLOSE_REFUSED, b"refused");
    }

    /// Resolves when a device has been a guest for too long.
    pub(crate) async fn overstayed(&self) {
        tokio::time::sleep(GUEST_PATIENCE).await;
        if self.is_guest() {
            self.connection.close(CLOSE_BUSY, b"busy");
        } else {
            std::future::pending().await
        }
    }

    fn is_alive(&self) -> bool {
        self.connection.close_reason().is_none()
    }
}

#[derive(Default)]
struct Peer {
    hints: Option<EndpointAddr>,
    links: Vec<Arc<Link>>,
    share: Arc<Share>,
    strikes: u32,
    banned_until: Option<Instant>,
    /// Downloads that use this device at the moment.
    downloads: usize,
    /// Held while dialling, so that callers share one attempt.
    dialing: Arc<tokio::sync::Mutex<()>>,
}

impl Peer {
    fn is_forgettable(&self) -> bool {
        self.hints.is_none() && self.links.is_empty() && self.strikes == 0 && self.downloads == 0
    }
}

/// Everything the tasks share. Holds no runtime, so tasks never keep it alive.
pub(crate) struct Core {
    pub(crate) endpoint: Endpoint,
    pub(crate) host: Arc<dyn Host>,
    pub(crate) settings: Settings,
    pub(crate) up: RateLimiter,
    pub(crate) down: RateLimiter,
    /// Turns at reading local content.
    pub(crate) readers: Arc<Semaphore>,
    pub(crate) serve_memory: Arc<Semaphore>,
    pub(crate) manifests: Semaphore,
    peers: Mutex<HashMap<DeviceId, Peer>>,
    guests: Arc<Semaphore>,
    events: mpsc::Sender<Event>,
    stopped: AtomicBool,
}

/// Runs blocking host code off the network threads.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|e| Error::internal(format!("a background task failed: {e}")))
}

pub(crate) fn endpoint_id(device: DeviceId) -> Result<EndpointId> {
    EndpointId::from_bytes(&device.0).map_err(|_| Error::malformed("this is not a device id"))
}

pub(crate) fn device_id(id: EndpointId) -> DeviceId {
    DeviceId(*id.as_bytes())
}

fn refused() -> Error {
    Error::new(ErrorKind::Unauthorized, "this device is blocked")
}

/// Turns a failure into a refusal if the other device closed the connection on
/// purpose, because trying again soon is pointless then.
pub(crate) fn explain(connection: &Connection, error: Error) -> Error {
    match connection.close_reason() {
        Some(ConnectionError::ApplicationClosed(close)) if close.error_code == CLOSE_REFUSED => {
            Error::new(ErrorKind::Unauthorized, "the other device refused the connection")
        }
        _ => error,
    }
}

impl Core {
    pub(crate) fn new(
        endpoint: Endpoint,
        host: Arc<dyn Host>,
        settings: Settings,
        events: mpsc::Sender<Event>,
    ) -> Self {
        Self {
            endpoint,
            host,
            up: RateLimiter::new(settings.upload_limit),
            down: RateLimiter::new(settings.download_limit),
            readers: Arc::new(Semaphore::new(settings.upload_readers.max(1))),
            serve_memory: Arc::new(Semaphore::new(SERVE_KIB as usize)),
            manifests: Semaphore::new(MAX_MANIFESTS),
            peers: Mutex::default(),
            guests: Arc::new(Semaphore::new(MAX_GUESTS)),
            events,
            stopped: AtomicBool::new(false),
            settings,
        }
    }

    /// Returns false if it was stopped before.
    pub(crate) fn stop(&self) -> bool {
        !self.stopped.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn check_running(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) {
            Err(Error::new(ErrorKind::Network, "networking has been stopped"))
        } else {
            Ok(())
        }
    }

    /// Events are sent while the peers are locked, so that they arrive in the
    /// order in which things happened.
    pub(crate) fn emit(&self, _peers: &MutexGuard<'_, impl Sized>, event: Event) {
        let _ = self.events.send(event);
    }

    pub(crate) fn announce(&self, event: Event) {
        self.emit(&self.peers.lock(), event);
    }

    pub(crate) fn set_hints(&self, device: DeviceId, hints: EndpointAddr) {
        self.peers.lock().entry(device).or_default().hints = Some(hints);
    }

    pub(crate) fn is_banned(&self, device: &DeviceId) -> bool {
        let mut peers = self.peers.lock();
        let Some(peer) = peers.get_mut(device) else { return false };
        match peer.banned_until {
            Some(until) if until > Instant::now() => true,
            Some(_) => {
                peer.banned_until = None;
                peer.strikes = 0;
                false
            }
            None => false,
        }
    }

    /// Records invalid behaviour; repeated offences disconnect the device.
    /// Every offence must be recorded exactly once.
    pub(crate) fn strike(&self, device: DeviceId) {
        let mut peers = self.peers.lock();
        // Device ids cost nothing to make up, so the memory of them is bounded.
        if peers.len() >= MAX_REMEMBERED {
            peers.retain(|_, p| p.hints.is_some() || !p.links.is_empty() || p.downloads > 0);
        }
        let peer = peers.entry(device).or_default();
        peer.strikes += 1;
        tracing::warn!(%device, strikes = peer.strikes, "invalid data from a device");
        if peer.strikes < self.settings.ban_after || peer.banned_until.is_some() {
            return;
        }
        peer.banned_until = Some(Instant::now() + self.settings.ban_duration);
        let links = peer.links.clone();
        self.emit(&peers, Event::Refused(device));
        drop(peers);
        links.iter().for_each(|link| link.refuse());
    }

    /// Holds a result against the device if it shows that it sent something
    /// invalid. Only for what the device sent: our own failures are not its fault.
    pub(crate) fn blame<T>(&self, device: DeviceId, checked: Result<T>) -> Result<T> {
        checked.inspect_err(|error| {
            if matches!(error.kind(), ErrorKind::Malformed | ErrorKind::LimitExceeded | ErrorKind::Corrupted) {
                self.strike(device);
            }
        })
    }

    /// The live connections to the device, oldest first.
    pub(crate) fn live(&self, device: &DeviceId) -> Vec<Arc<Link>> {
        let peers = self.peers.lock();
        let links = peers.get(device).map(|p| p.links.as_slice()).unwrap_or_default();
        links.iter().filter(|l| l.is_alive()).cloned().collect()
    }

    #[cfg(test)]
    pub(crate) fn remembered(&self) -> usize {
        self.peers.lock().len()
    }

    /// Closes the connections to a device.
    pub(crate) fn disconnect(&self, device: &DeviceId) {
        let links = self.peers.lock().get(device).map(|p| p.links.clone()).unwrap_or_default();
        links.iter().for_each(|link| link.connection.close(CLOSE_DONE, b"bye"));
    }

    /// Adds a connection and serves it until it closes. Refuses one more from a
    /// device that already has too many.
    fn register(
        self: &Arc<Self>,
        connection: Connection,
        incoming: bool,
        extra: bool,
        guest: Option<OwnedSemaphorePermit>,
    ) {
        let device = device_id(connection.remote_id());
        let link = {
            let mut peers = self.peers.lock();
            let peer = peers.entry(device).or_default();
            if incoming && peer.links.len() >= MAX_PEER_CONNECTIONS {
                drop(peers);
                return connection.close(CLOSE_BUSY, b"busy");
            }
            let link = Arc::new(Link {
                device,
                connection,
                share: peer.share.clone(),
                extra,
                guest: Mutex::new(guest),
                latency: AtomicU64::new(u64::MAX),
                window: AtomicU64::new(0),
            });
            peer.links.push(link.clone());
            if peer.links.len() == 1 {
                self.emit(&peers, Event::Connected(device));
            }
            link
        };
        let core = self.clone();
        tokio::spawn(async move {
            server::serve(&core, &link).await;
            let mut peers = core.peers.lock();
            let Some(peer) = peers.get_mut(&device) else { return };
            peer.links.retain(|l| !Arc::ptr_eq(l, &link));
            if peer.links.is_empty() {
                if peer.is_forgettable() {
                    peers.remove(&device);
                }
                core.emit(&peers, Event::Disconnected(device));
            }
        });
    }

    /// A live connection to the device, dialling if there is none.
    pub(crate) async fn connection(self: &Arc<Self>, device: DeviceId) -> Result<Connection> {
        self.check_running()?;
        if self.is_banned(&device) {
            return Err(refused());
        }
        let host = self.host.clone();
        if blocking(move || host.is_blocked(&device)).await? {
            return Err(refused());
        }
        if let Some(link) = self.live(&device).first() {
            return Ok(link.connection.clone());
        }
        let _dialing = self.lock_dialing(device).await;
        match self.live(&device).first() {
            Some(link) => Ok(link.connection.clone()),
            None => self.dial(device, false).await,
        }
    }

    async fn lock_dialing(&self, device: DeviceId) -> tokio::sync::OwnedMutexGuard<()> {
        let dialing = self.peers.lock().entry(device).or_default().dialing.clone();
        dialing.lock_owned().await
    }

    async fn dial(self: &Arc<Self>, device: DeviceId, extra: bool) -> Result<Connection> {
        let id = endpoint_id(device)?;
        let hints = self.peers.lock().get(&device).and_then(|p| p.hints.clone());
        let address = hints.unwrap_or_else(|| EndpointAddr::new(id));
        let timeout = self.settings.connect_timeout;
        let connection = tokio::time::timeout(timeout, async {
            let connection = self.endpoint.connect(address, wire::ALPN).await.map_err(network)?;
            match greet(&connection, timeout).await {
                Ok(()) => Ok(connection),
                Err(error) => Err(explain(&connection, error)),
            }
        })
        .await
        .map_err(|_| network("the device did not answer"))??;
        self.register(connection.clone(), false, extra, None);
        Ok(connection)
    }

    /// Opens further connections to a device until there are `wanted`. Failing
    /// is fine: the device may not allow that many.
    async fn widen(self: &Arc<Self>, device: DeviceId, wanted: usize) {
        let _dialing = self.lock_dialing(device).await;
        let missing = wanted.min(MAX_PEER_CONNECTIONS).saturating_sub(self.live(&device).len());
        let mut dials = JoinSet::new();
        for _ in 0..missing {
            let core = self.clone();
            dials.spawn(async move { core.dial(device, true).await });
        }
        while let Some(dialed) = dials.join_next().await {
            if let Ok(Err(error)) = dialed {
                tracing::debug!(%device, %error, "no further connection");
            }
        }
    }

    /// Accepts one incoming connection and performs the version handshake.
    async fn welcome(self: &Arc<Self>, incoming: iroh::endpoint::Incoming) -> Result<()> {
        let idle = self.settings.connect_timeout;
        let connection = incoming.await.map_err(network)?;
        let device = device_id(connection.remote_id());
        let host = self.host.clone();
        let (blocked, known) = blocking(move || (host.is_blocked(&device), host.is_known(&device))).await?;
        if blocked || self.is_banned(&device) {
            connection.close(CLOSE_REFUSED, b"refused");
            return Ok(());
        }
        let mut guest = None;
        if !known {
            let Ok(place) = self.guests.clone().try_acquire_owned() else {
                connection.close(CLOSE_BUSY, b"busy");
                return Ok(());
            };
            guest = Some(place);
            connection.set_receive_window(VarInt::from_u32(GUEST_WINDOW));
            connection.set_max_concurrent_bi_streams(VarInt::from_u32(GUEST_STREAMS));
        }
        let (mut send, mut recv) = connection.accept_bi().await.map_err(network)?;
        let greeting = self.blame(device, wire::read_message::<Request>(&mut recv, idle).await)?;
        let Request::Hello { min, max } = greeting.0 else {
            return self.blame(device, Err(wire::invalid("no greeting")));
        };
        let compatible = (min..=max).contains(&wire::VERSION);
        let answer = if compatible { Response::Welcome { version: wire::VERSION } } else { Response::Refused };
        send.write_all(&wire::encode(&answer)?).await.map_err(network)?;
        send.finish().map_err(network)?;
        if compatible {
            self.register(connection, true, false, guest);
        } else {
            connection.closed().await;
        }
        Ok(())
    }

    pub(crate) async fn accept_loop(self: Arc<Self>) {
        let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        while let Some(incoming) = self.endpoint.accept().await {
            let open: usize = self.peers.lock().values().map(|p| p.links.len()).sum();
            let Some(place) = places.clone().try_acquire_owned().ok().filter(|_| open < MAX_CONNECTIONS) else {
                incoming.refuse();
                continue;
            };
            let core = self.clone();
            tokio::spawn(async move {
                let timeout = core.settings.connect_timeout;
                if let Ok(Err(error)) = tokio::time::timeout(timeout, core.welcome(incoming)).await {
                    tracing::debug!(%error, "an incoming connection failed");
                }
                drop(place);
            });
        }
    }
}

/// The first exchange on a connection we opened: which protocol version to use.
async fn greet(connection: &Connection, idle: Duration) -> Result<()> {
    let (mut send, mut recv) = connection.open_bi().await.map_err(network)?;
    let hello = wire::encode(&Request::Hello { min: wire::VERSION, max: wire::VERSION })?;
    send.write_all(&hello).await.map_err(network)?;
    send.finish().map_err(network)?;
    match wire::read_message::<Response>(&mut recv, idle).await? {
        (Response::Welcome { version: wire::VERSION }, _) => Ok(()),
        _ => Err(Error::new(ErrorKind::Unsupported, "the other device uses an incompatible version")),
    }
}

/// Direct as soon as one connection is.
pub(crate) fn state_of(links: &[Arc<Link>]) -> ConnectionState {
    let relayed = |l: &Arc<Link>| l.connection.paths().iter().any(|p| p.is_selected() && p.is_relay());
    match links {
        [] => ConnectionState::Offline,
        all if all.iter().all(relayed) => ConnectionState::Relayed,
        _ => ConnectionState::Direct,
    }
}

/// A download that uses a device. The connections it added close with the last
/// one.
pub(crate) struct Usage {
    core: Arc<Core>,
    device: DeviceId,
}

impl Usage {
    pub(crate) fn new(core: Arc<Core>, device: DeviceId) -> Self {
        core.peers.lock().entry(device).or_default().downloads += 1;
        Self { core, device }
    }

    pub(crate) async fn widen(&self, wanted: usize) {
        self.core.widen(self.device, wanted).await;
    }
}

impl Drop for Usage {
    fn drop(&mut self) {
        let mut peers = self.core.peers.lock();
        let Some(peer) = peers.get_mut(&self.device) else { return };
        peer.downloads -= 1;
        if peer.downloads > 0 {
            return;
        }
        let links = peer.links.clone();
        if peer.is_forgettable() {
            peers.remove(&self.device);
        }
        drop(peers);
        links.iter().filter(|l| l.extra).for_each(|link| link.connection.close(CLOSE_DONE, b"done"));
    }
}
