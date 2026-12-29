//! The node: runtime, endpoint and the blocking interface.

use std::future::Future;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use iroh::endpoint::{BindOpts, PortmapperConfig, QuicTransportConfig, VarInt, presets};
use iroh::{Endpoint, RelayMode, RelayUrl, SecretKey, Watcher};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use tokio::runtime::Runtime;
use udm_core::{BuildId, CollectionId, DeviceId, Error, ErrorKind, Manifest, OpContext, Result};

use crate::host::{CollectionOffer, Event, Host};
use crate::peers::{Core, PEER_STREAMS, RECEIVE_WINDOW, device_id, endpoint_id, state_of};
use crate::wire::{self, MAX_INVITATION_BYTES, MAX_SYNC_BYTES, Request, Response, network};
use crate::{LandingStore, Relays, RemoteBlobs, Settings, address, client};

/// What devices of this app call their announcements.
const LOCAL_SERVICE: &str = "udm";

/// How a device is reached at the moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Offline,
    Direct,
    Relayed,
}

/// Bytes moved since the node started: requests, answers and content, without
/// transport overhead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Traffic {
    pub sent: u64,
    pub received: u64,
}

/// The runtime, shut down without waiting so that it may be dropped anywhere.
pub(crate) struct Background(Option<Runtime>);

impl Background {
    fn runtime(&self) -> &Runtime {
        self.0.as_ref().expect("the runtime lives until drop")
    }

    pub(crate) fn block_on<T>(&self, future: impl Future<Output = T>) -> T {
        self.runtime().block_on(future)
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// This device on the network.
pub struct Node {
    core: Arc<Core>,
    runtime: Arc<Background>,
}

impl Node {
    /// Binds the endpoint and starts serving. Nothing touches the network
    /// before this call.
    pub fn start(secret: [u8; 32], settings: Settings, host: Arc<dyn Host>) -> Result<Self> {
        let failed = |e| Error::internal(format!("could not start networking: {e}"));
        // iroh asks Windows for the default route through COM, on threads that never
        // enter it. The library in between (`wmi`) keeps COM up only if it finds it
        // down, and otherwise relies on whoever is in it to stay.
        udm_platform::keep_com();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .thread_name("udm-network")
            .enable_all()
            .build()
            .map_err(failed)?;
        let runtime = Background(Some(runtime));
        let endpoint = runtime.block_on(async {
            match bind(secret, &settings, settings.port).await {
                Err(error) if settings.port != 0 => {
                    tracing::info!(%error, "the usual port is taken; using another one");
                    bind(secret, &settings, 0).await
                }
                result => result,
            }
        })?;
        let (events, received) = mpsc::channel::<Event>();
        let listener = host.clone();
        std::thread::Builder::new()
            .name("udm-network-events".into())
            .spawn(move || received.into_iter().for_each(|event| listener.event(event)))
            .map_err(failed)?;
        let core = Arc::new(Core::new(endpoint, host, settings, events));
        runtime.runtime().spawn(core.clone().accept_loop());
        Ok(Self { core, runtime: Arc::new(runtime) })
    }

    /// Closes every connection and the endpoint. Running downloads and further
    /// calls fail.
    pub fn stop(&self) {
        if !self.core.stop() {
            return;
        }
        let close = async { tokio::time::timeout(Duration::from_secs(3), self.core.endpoint.close()).await };
        if self.runtime.block_on(close).is_err() {
            tracing::warn!("networking did not shut down in time");
        }
    }

    pub fn id(&self) -> DeviceId {
        device_id(self.core.endpoint.id())
    }

    /// Where others can try to reach this device, for invitations.
    pub fn address_hints(&self) -> Vec<u8> {
        let current = self.core.endpoint.addr();
        let bound = self.core.endpoint.bound_sockets().into_iter().filter(|s| !s.ip().is_unspecified());
        address::encode(current.ip_addrs().copied().chain(bound), current.relay_urls().map(|url| url.to_string()))
    }

    /// The port this device listens on, to be given as [`Settings::port`] next
    /// time.
    pub fn port(&self) -> u16 {
        // Where there is one for each kind of address, the same is asked for.
        let sockets = self.core.endpoint.bound_sockets();
        sockets.iter().find(|socket| socket.is_ipv4()).or(sockets.first()).map_or(0, SocketAddr::port)
    }

    /// Whether a relay server is connected, without which devices outside the
    /// local network can hardly reach this one. Never with [`Relays::Disabled`].
    pub fn has_relay(&self) -> bool {
        self.core.endpoint.home_relay_status().get().iter().any(|relay| relay.is_connected())
    }

    /// Remembers where a device was said to be. The hints are only a place to
    /// try; the device still has to prove its identity.
    pub fn add_address(&self, device: DeviceId, hints: &[u8]) -> Result<()> {
        let address = address::decode(endpoint_id(device)?, hints)?;
        self.core.set_hints(device, address);
        Ok(())
    }

    pub fn connect(&self, device: DeviceId) -> Result<()> {
        self.runtime.block_on(self.core.connection(device)).map(drop)
    }

    /// Closes the connections to a device, for example after revoking it.
    pub fn disconnect(&self, device: DeviceId) {
        self.core.disconnect(&device);
    }

    pub fn connection_state(&self, device: DeviceId) -> ConnectionState {
        state_of(&self.core.live(&device))
    }

    /// Round trip through the application protocol, connecting first if needed.
    pub fn ping(&self, device: DeviceId) -> Result<Duration> {
        self.connect(device)?;
        let start = std::time::Instant::now();
        self.call(device, &Request::Ping, |response| match response {
            Response::Pong => Ok(start.elapsed()),
            other => Err(other),
        })
    }

    /// What the device can provide to us. Also reported as
    /// [`Event::OffersReceived`].
    pub fn offers(&self, device: DeviceId) -> Result<Vec<CollectionOffer>> {
        let offers = self.call(device, &Request::Offers, |response| match response {
            Response::Offers(offers) => Ok(offers),
            other => Err(other),
        })?;
        let offers = self.core.blame(device, wire::accept_offers(offers, device))?;
        self.core.announce(Event::OffersReceived(device, offers.clone()));
        Ok(offers)
    }

    /// The validated manifest of `build`, whose identity is checked against it.
    pub fn fetch_manifest(
        &self,
        device: DeviceId,
        collection: CollectionId,
        build: BuildId,
        ctx: &OpContext,
    ) -> Result<Manifest> {
        let fetch = client::manifest(&self.core, device, collection, build, ctx);
        let manifest = self.runtime.block_on(client::cancellable(ctx, fetch));
        self.core.blame(device, manifest)
    }

    /// Exchanges opaque group and metadata bytes with a device, at most
    /// [`crate::MAX_SYNC_BYTES`] each way.
    pub fn sync(&self, device: DeviceId, request: Vec<u8>) -> Result<Vec<u8>> {
        self.try_sync(device, request)?.ok_or_else(|| client::unexpected(&Response::Failed))
    }

    /// The same, but `None` where the device is there and says that it could
    /// not answer, as one does that does not know the question.
    pub fn try_sync(&self, device: DeviceId, request: Vec<u8>) -> Result<Option<Vec<u8>>> {
        check_size(&request, MAX_SYNC_BYTES)?;
        self.call(device, &Request::Sync(request), |response| match response {
            Response::Sync(reply) => Ok(Some(reply)),
            Response::Failed => Ok(None),
            other => Err(other),
        })
    }

    /// Presents an invitation and returns the inviter's answer.
    pub fn accept_invitation(&self, device: DeviceId, invitation: Vec<u8>) -> Result<Vec<u8>> {
        check_size(&invitation, MAX_INVITATION_BYTES)?;
        self.call(device, &Request::Invite(invitation), |response| match response {
            Response::Invite(reply) => Ok(reply),
            other => Err(other),
        })
    }

    /// A blob source that downloads from `peers` into `store`. At most 64
    /// peers are used.
    pub fn remote_blobs(
        &self,
        collection: CollectionId,
        peers: Vec<DeviceId>,
        store: Arc<dyn LandingStore>,
    ) -> RemoteBlobs {
        RemoteBlobs::new(self.core.clone(), self.runtime.clone(), collection, peers, store)
    }

    /// Changes the rate limits, in bytes per second. `None` is unlimited.
    pub fn set_limits(&self, upload: Option<u64>, download: Option<u64>) {
        self.core.up.set_rate(upload);
        self.core.down.set_rate(download);
    }

    pub fn traffic(&self) -> Traffic {
        Traffic { sent: self.core.up.total(), received: self.core.down.total() }
    }

    #[cfg(test)]
    pub(crate) fn core(&self) -> &Arc<Core> {
        &self.core
    }

    /// Makes a request; `expected` picks the fitting answer or returns it.
    fn call<T>(
        &self,
        device: DeviceId,
        request: &Request,
        expected: impl FnOnce(Response) -> std::result::Result<T, Response>,
    ) -> Result<T> {
        let response = self.runtime.block_on(client::call(&self.core, device, request));
        let answer = response.and_then(|response| expected(response).map_err(|other| client::unexpected(&other)));
        self.core.blame(device, answer)
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        // Dropping inside a task must not block; the runtime then ends the
        // endpoint without a farewell.
        if tokio::runtime::Handle::try_current().is_err() {
            self.stop();
        }
    }
}

fn check_size(message: &[u8], limit: usize) -> Result<()> {
    if message.len() > limit {
        return Err(Error::new(ErrorKind::LimitExceeded, "this is too large to send to another device"));
    }
    Ok(())
}

async fn bind(secret: [u8; 32], settings: &Settings, port: u16) -> Result<Endpoint> {
    // The defaults are tuned for 100 Mbit/s; these let one peer fill a gigabit
    // line across a continent.
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(VarInt::from_u32(PEER_STREAMS))
        .max_concurrent_uni_streams(VarInt::from_u32(0))
        .stream_receive_window(VarInt::from_u32(RECEIVE_WINDOW / 2))
        .receive_window(VarInt::from_u32(RECEIVE_WINDOW))
        .send_window(2 * u64::from(RECEIVE_WINDOW))
        .build();
    // Only the public lookup preset publishes anything about this device.
    let mut builder =
        if settings.public_discovery { Endpoint::builder(presets::N0) } else { Endpoint::builder(presets::Minimal) };
    builder = builder.relay_mode(match &settings.relays {
        Relays::Disabled => RelayMode::Disabled,
        Relays::Default => RelayMode::Default,
        Relays::Custom(url) => {
            let url: RelayUrl = url.parse().map_err(|_| Error::malformed("the relay address is not a web address"))?;
            RelayMode::custom([url])
        }
    });
    // Asking the router for a port mapping only makes sense for connections
    // from outside the local network.
    if settings.relays == Relays::Disabled && !settings.public_discovery {
        builder = builder.portmapper_config(PortmapperConfig::Disabled);
    }
    match settings.bind {
        Some(mut address) => {
            if address.port() == 0 {
                address.set_port(port);
            }
            builder = builder.clear_ip_transports().bind_addr(address).map_err(network)?;
        }
        None if port != 0 => {
            // As by default: IPv6 only where there is any.
            let (four, six) = ((Ipv4Addr::UNSPECIFIED, port), (Ipv6Addr::UNSPECIFIED, port));
            let optional = BindOpts::default().set_is_required(false);
            builder = builder.clear_ip_transports().bind_addr(four).map_err(network)?;
            builder = builder.bind_addr_with_opts(six, optional).map_err(network)?;
        }
        None => {}
    }
    let endpoint = builder
        .secret_key(SecretKey::from_bytes(&secret))
        .alpns(vec![wire::ALPN.to_vec()])
        .transport_config(transport)
        .bind()
        .await
        .map_err(network)?;
    if settings.local_discovery {
        announce(&endpoint)?;
    }
    Ok(endpoint)
}

/// Its own name on the local network, so that only this app's devices are asked
/// and answered. A network that does not let it be done is no reason to stay
/// offline: addresses and relays still work.
fn announce(endpoint: &Endpoint) -> Result<()> {
    let lookups = endpoint.address_lookup().map_err(network)?;
    match MdnsAddressLookup::builder().service_name(LOCAL_SERVICE).build(endpoint.id()) {
        Ok(local) => lookups.add(local),
        Err(error) => tracing::warn!(%error, "devices on this network cannot be found by themselves"),
    }
    Ok(())
}
