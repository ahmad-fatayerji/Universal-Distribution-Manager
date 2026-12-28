//! Peers that speak the protocol badly or ask for too much, against a real node.

use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{Connection, ConnectionError, VarInt, presets};
use iroh::{Endpoint, EndpointId, RelayMode, SecretKey};
use parking_lot::Mutex;
use udm_core::testkit::random_bytes;
use udm_core::{BlobSource, BuildId, CollectionId, ContentHash, DeviceId, ErrorKind, MemoryBlobs, OpContext};

use crate::peers::Usage;
use crate::wire::{self, ITEM_RAW, ITEM_ZSTD, Request, Response};
use crate::{Event, Host, Node, Relays, Settings, address};

/// Knows everybody, or only those who presented an invitation.
#[derive(Default)]
struct TestHost {
    invited: Option<Mutex<Vec<DeviceId>>>,
    events: Mutex<Vec<Event>>,
}

impl Host for TestHost {
    fn is_known(&self, device: &DeviceId) -> bool {
        self.invited.as_ref().is_none_or(|invited| invited.lock().contains(device))
    }
    fn accept_invitation(&self, device: &DeviceId, _: &[u8]) -> udm_core::Result<Vec<u8>> {
        self.invited.as_ref().unwrap().lock().push(*device);
        Ok(Vec::new())
    }
    fn event(&self, event: Event) {
        self.events.lock().push(event);
    }
}

fn node_with(host: Arc<TestHost>) -> Node {
    let settings = Settings {
        relays: Relays::Disabled,
        public_discovery: false,
        bind: Some("127.0.0.1:0".parse().unwrap()),
        connect_timeout: Duration::from_secs(3),
        request_timeout: Duration::from_secs(2),
        stall_timeout: Duration::from_secs(3),
        ..Settings::default()
    };
    Node::start([1; 32], settings, host).unwrap()
}

fn node() -> Node {
    node_with(Arc::default())
}

/// A bare endpoint. The same `seed` is the same device.
async fn endpoint(seed: u8) -> Endpoint {
    Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[seed; 32]))
        .alpns(vec![wire::ALPN.to_vec()])
        .relay_mode(RelayMode::Disabled)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .bind()
        .await
        .unwrap()
}

async fn dial(endpoint: &Endpoint, node: &Node) -> Connection {
    let id = EndpointId::from_bytes(&node.id().0).unwrap();
    let address = address::decode(id, &node.address_hints()).unwrap();
    endpoint.connect(address, wire::ALPN).await.unwrap()
}

/// Sends raw bytes on a new stream and returns whatever comes back.
async fn exchange(connection: &Connection, bytes: &[u8]) -> Option<Vec<u8>> {
    let (mut send, mut recv) = connection.open_bi().await.ok()?;
    send.write_all(bytes).await.ok()?;
    send.finish().ok()?;
    recv.read_to_end(1024).await.ok()
}

/// Greets the node and returns whether it let us in.
async fn greet(connection: &Connection) -> bool {
    let hello = wire::encode(&Request::Hello { min: 1, max: 9 }).unwrap();
    exchange(connection, &hello).await == Some(wire::encode(&Response::Welcome { version: 1 }).unwrap())
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap()
}

async fn eventually(what: &str, mut happened: impl FnMut() -> bool) {
    for _ in 0..300 {
        if happened() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} did not happen");
}

#[test]
fn an_oversized_or_garbled_message_is_dropped_and_repeats_disconnect() {
    let node = node();
    runtime().block_on(async {
        let endpoint = endpoint(2).await;
        let connection = dial(&endpoint, &node).await;
        assert!(greet(&connection).await);
        let ping = wire::encode(&Request::Ping).unwrap();
        let pong = wire::encode(&Response::Pong).unwrap();
        assert_eq!(exchange(&connection, &ping).await, Some(pong.clone()));
        // A claimed 4 GiB body is rejected from the header alone.
        assert_ne!(exchange(&connection, &[6, 255, 255, 255, 255]).await, Some(pong.clone()));
        assert_eq!(exchange(&connection, &ping).await, Some(pong.clone()), "one mistake is tolerated");
        assert!(exchange(&connection, &[200, 1, 0, 0, 0, 0]).await.is_none_or(|a| a.is_empty()));
        assert_eq!(exchange(&connection, &ping).await, Some(pong.clone()), "a second one as well");
        assert!(exchange(&connection, &[4, 3, 0, 0, 0, 9, 9, 9]).await.is_none_or(|a| a.is_empty()));
        tokio::time::timeout(Duration::from_secs(3), connection.closed()).await.expect("disconnected");
        // And it stays refused.
        assert!(!greet(&dial(&endpoint, &node).await).await);
    });
}

#[test]
fn versions_are_negotiated_and_the_greeting_is_required() {
    let node = node();
    runtime().block_on(async {
        let endpoint = endpoint(2).await;
        let connection = dial(&endpoint, &node).await;
        let future = wire::encode(&Request::Hello { min: 2, max: 3 }).unwrap();
        let refused = wire::encode(&Response::Refused).unwrap();
        assert_eq!(exchange(&connection, &future).await, Some(refused));
        connection.close(VarInt::from_u32(0), b"");

        let connection = dial(&endpoint, &node).await;
        let ping = wire::encode(&Request::Ping).unwrap();
        assert!(exchange(&connection, &ping).await.is_none_or(|a| a.is_empty()));
    });
}

#[test]
fn strangers_cannot_take_all_places_and_leave_theirs_when_invited() {
    let host = Arc::new(TestHost { invited: Some(Mutex::default()), ..TestHost::default() });
    let node = node_with(host);
    runtime().block_on(async {
        let mut guests = Vec::new();
        for seed in 10..26 {
            let endpoint = endpoint(seed).await;
            let connection = dial(&endpoint, &node).await;
            assert!(greet(&connection).await, "guest {seed}");
            guests.push((endpoint, connection));
        }
        let late = endpoint(26).await;
        let connection = dial(&late, &node).await;
        assert!(!greet(&connection).await, "all places are taken");
        let reason = connection.closed().await;
        assert!(matches!(reason, ConnectionError::ApplicationClosed(c) if c.error_code == VarInt::from_u32(2)));

        let invite = wire::encode(&Request::Invite(b"invitation".to_vec())).unwrap();
        exchange(&guests[0].1, &invite).await.unwrap();
        assert!(greet(&dial(&late, &node).await).await, "one place is free again");
        // The one that was invited is not limited to two streams any more.
        let mut streams = Vec::new();
        for _ in 0..8 {
            let open = tokio::time::timeout(Duration::from_secs(2), guests[0].1.open_bi());
            streams.push(open.await.expect("more streams are allowed").unwrap());
        }
    });
}

#[test]
fn a_device_gets_only_so_many_connections() {
    let node = node();
    runtime().block_on(async {
        let endpoint = endpoint(2).await;
        let mut connections = Vec::new();
        for _ in 0..8 {
            let connection = dial(&endpoint, &node).await;
            assert!(greet(&connection).await);
            connections.push(connection);
        }
        // The greeting is answered before the connection counts.
        let ninth = dial(&endpoint, &node).await;
        greet(&ninth).await;
        let closed = tokio::time::timeout(Duration::from_secs(3), ninth.closed()).await;
        assert!(matches!(closed, Ok(ConnectionError::ApplicationClosed(c)) if c.error_code == VarInt::from_u32(2)));
        let ping = wire::encode(&Request::Ping).unwrap();
        assert!(exchange(&connections[0], &ping).await.is_some(), "the others still work");
    });
}

#[test]
fn made_up_devices_do_not_fill_the_memory() {
    let node = node();
    let friend = DeviceId([9; 32]);
    let friend = [friend, DeviceId([1; 32]), DeviceId([3; 32])]
        .into_iter()
        .find(|id| node.add_address(*id, &node.address_hints()).is_ok())
        .expect("one of these is a valid key");
    for i in 0..20_000u32 {
        node.core().strike(DeviceId(ContentHash::of(&i.to_le_bytes()).0));
    }
    assert!(node.core().remembered() <= 4096);
    // Those we were told how to reach are not forgotten.
    let before = node.core().remembered();
    node.add_address(friend, &node.address_hints()).unwrap();
    assert_eq!(node.core().remembered(), before);
}

#[test]
fn additional_connections_close_with_the_last_download() {
    let (node, host) = (node(), Arc::new(TestHost::default()));
    let other = Node::start(
        [5; 32],
        Settings {
            relays: Relays::Disabled,
            public_discovery: false,
            bind: Some("127.0.0.1:0".parse().unwrap()),
            ..Settings::default()
        },
        host.clone(),
    )
    .unwrap();
    node.add_address(other.id(), &other.address_hints()).unwrap();
    node.connect(other.id()).unwrap();
    let live = || node.core().live(&other.id()).len();
    runtime().block_on(async {
        let one = Usage::new(node.core().clone(), other.id());
        let two = Usage::new(node.core().clone(), other.id());
        // Connections are served by tasks of whoever opens them.
        one.widen(4).await;
        assert_eq!(live(), 4);
        drop(one);
        assert_eq!(live(), 4, "still in use");
        drop(two);
        eventually("closing the additional connections", || live() == 1).await;
        eventually("noticing that", || other.core().live(&node.id()).len() == 1).await;
    });
    node.ping(other.id()).unwrap();
    let events = host.events.lock();
    assert!(!events.contains(&Event::Disconnected(node.id())), "the device was connected all the time");
}

fn parse(message: &[u8]) -> Option<Request> {
    let (header, body) = message.split_first_chunk()?;
    let (tag, _) = wire::parse_header::<Request>(*header).ok()?;
    wire::decode(tag, body).ok()
}

/// A server that greets properly, says it has every blob, and answers
/// everything else with `answer`.
async fn dishonest(endpoint: Endpoint, answer: Vec<u8>) {
    while let Some(incoming) = endpoint.accept().await {
        let Ok(connection) = incoming.await else { continue };
        let answer = answer.clone();
        tokio::spawn(async move {
            while let Ok((mut send, mut recv)) = connection.accept_bi().await {
                let request = recv.read_to_end(1 << 20).await.unwrap_or_default();
                let reply = match parse(&request) {
                    Some(Request::Hello { .. }) => wire::encode(&Response::Welcome { version: 1 }).unwrap(),
                    Some(Request::Availability { blobs, .. }) => {
                        wire::encode(&Response::Availability(vec![0xff; blobs.len().div_ceil(8)])).unwrap()
                    }
                    _ => answer.clone(),
                };
                let _ = send.write_all(&reply).await;
                let _ = send.finish();
            }
        });
    }
}

/// Runs `ask` against a server that gives a wrong answer, and returns the kind
/// of error and how often the device can do that before it is refused.
fn against<T>(answer: Vec<u8>, ask: impl Fn(&Node, DeviceId) -> udm_core::Result<T>) -> (ErrorKind, usize) {
    let host = Arc::new(TestHost::default());
    let node = node_with(host.clone());
    let runtime = runtime();
    let endpoint = runtime.block_on(endpoint(7));
    let device = DeviceId(*endpoint.id().as_bytes());
    let hints = address::encode(endpoint.bound_sockets(), std::iter::empty());
    node.add_address(device, &hints).unwrap();
    runtime.spawn(dishonest(endpoint, answer));
    let Err(first) = ask(&node, device) else { panic!("a wrong answer was accepted") };
    let mut tolerated = 1;
    while tolerated < 6 && !host.events.lock().contains(&Event::Refused(device)) {
        let _ = ask(&node, device);
        tolerated += 1;
        std::thread::sleep(Duration::from_millis(20));
    }
    (first.kind(), tolerated)
}

#[test]
fn wrong_answers_are_rejected_and_counted_once() {
    // `ban_after` is 3, and 6 means never.
    let ping = |node: &Node, device| node.ping(device);
    assert_eq!(against(vec![70, 0xff, 0xff, 0xff, 0xff], ping), (ErrorKind::LimitExceeded, 3));
    assert_eq!(against(vec![9, 0, 0, 0, 0], ping), (ErrorKind::Malformed, 3));
    assert_eq!(against(wire::encode(&Response::Blobs).unwrap(), ping), (ErrorKind::Malformed, 3));
    // Ending early looks the same as a program that is being closed.
    assert_eq!(against(vec![72, 1], ping), (ErrorKind::Network, 6));
    assert_eq!(against(wire::encode(&Response::Failed).unwrap(), ping), (ErrorKind::Network, 6));
}

#[test]
fn hostile_manifests_are_rejected() {
    let fetch = |node: &Node, device| {
        node.fetch_manifest(device, CollectionId::new(), BuildId([1; 32]), &OpContext::detached())
    };
    let announce = |raw_len| wire::encode(&Response::Manifest { raw_len }).unwrap();
    assert_eq!(against(announce(u64::MAX), fetch), (ErrorKind::LimitExceeded, 3));
    // More than announced: a small frame that unpacks to 100 MB.
    let bomb = zstd::bulk::compress(&vec![0; 100_000_000], 1).unwrap();
    assert_eq!(against([announce(1000), bomb].concat(), fetch), (ErrorKind::Malformed, 3));
    // Frames that unpack to nothing could go on for ever: it stops reading.
    let empty = zstd::bulk::compress(&[], 1).unwrap().repeat(1_000_000);
    let bounded = |node: &Node, device| {
        let result = fetch(node, device);
        assert!(node.traffic().received < 1_000_000);
        result
    };
    assert_eq!(against([announce(1000), empty].concat(), bounded), (ErrorKind::Malformed, 3));
    assert_eq!(against([announce(1000), random_bytes(1, 500)].concat(), fetch), (ErrorKind::Malformed, 3));
}

#[test]
fn wrong_content_never_reaches_the_store() {
    let source = MemoryBlobs::new();
    let blobs = [source.insert(random_bytes(1, 5000)), source.insert(random_bytes(2, 5000))];
    let content = |encoding, body: Vec<u8>| {
        let header = wire::item_header(encoding, body.len()).to_vec();
        [wire::encode(&Response::Blobs).unwrap(), header, body].concat()
    };
    let zeros = zstd::bulk::compress(&vec![0; 100_000_000], 1).unwrap();
    for answer in [
        content(ITEM_RAW, vec![0; 5000]),
        content(ITEM_RAW, vec![0; 4999]),
        content(ITEM_RAW, random_bytes(1, 5000).into_iter().chain([0]).collect()),
        content(ITEM_ZSTD, random_bytes(1, 5000)),
        content(ITEM_ZSTD, zeros[..5000.min(zeros.len())].to_vec()),
        content(9, vec![0; 5000]),
    ] {
        let landing = Arc::new(MemoryBlobs::new());
        let (kind, tolerated) = against(answer, |node, device| {
            node.remote_blobs(CollectionId::new(), vec![device], landing.clone())
                .prepare(&blobs, &OpContext::detached())
        });
        assert_eq!((kind, tolerated), (ErrorKind::MissingData, 3));
        assert!(landing.is_empty());
    }
    // What came before the wrong part is kept.
    let landing = Arc::new(MemoryBlobs::new());
    let answer = [content(ITEM_RAW, random_bytes(1, 5000)), vec![9; 5]].concat();
    let (kind, _) = against(answer, |node, device| {
        node.remote_blobs(CollectionId::new(), vec![device], landing.clone()).prepare(&blobs, &OpContext::detached())
    });
    assert_eq!((kind, landing.len()), (ErrorKind::MissingData, 1));
}
