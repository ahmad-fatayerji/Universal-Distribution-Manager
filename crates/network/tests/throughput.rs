//! Loopback speed. Run with
//! `cargo test -p udm-network --release --test throughput -- --ignored --nocapture --test-threads=1`.

mod support;

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::time::{Duration, Instant};

use support::*;
use udm_core::testkit::random_bytes;
use udm_core::{
    BlobRef, BlobSink, BlobSource, CollectionId, ContentHash, Error, ErrorKind, MemoryBlobs, OpContext, Result,
};
use udm_network::{LandingStore, Settings};

const MIB: f64 = 1024.0 * 1024.0;

/// Remembers what arrived without keeping it, so that only the network is measured.
#[derive(Default)]
struct Discard(Mutex<HashSet<BlobRef>>);

impl BlobSource for Discard {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.0.lock().unwrap().contains(blob)
    }
    fn read(&self, _: &BlobRef) -> Result<Vec<u8>> {
        Err(Error::new(ErrorKind::MissingData, "not kept"))
    }
}

impl BlobSink for Discard {
    fn put(&self, blob: &BlobRef, _: &[u8]) -> Result<()> {
        self.0.lock().unwrap().insert(*blob);
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        Ok(())
    }
}

/// All blobs one after the other in a file, deleted when dropped.
struct Pack {
    path: PathBuf,
    file: File,
    end: AtomicU64,
    places: RwLock<HashMap<BlobRef, u64>>,
}

#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
}
#[cfg(windows)]
fn write_at(file: &File, bytes: &[u8], offset: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_write(file, bytes, offset)
}
#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, offset)
}
#[cfg(unix)]
fn write_at(file: &File, bytes: &[u8], offset: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(file, bytes, offset)
}

impl Pack {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("udm-network-{}-{name}", std::process::id()));
        let file = File::options().read(true).write(true).create_new(true).open(&path).unwrap();
        Self { path, file, end: AtomicU64::new(0), places: RwLock::default() }
    }
}

impl BlobSource for Pack {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.places.read().unwrap().contains_key(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        let offset = *self.places.read().unwrap().get(blob).unwrap();
        let mut bytes = vec![0; blob.len as usize];
        assert_eq!(read_at(&self.file, &mut bytes, offset).unwrap(), bytes.len());
        // What a real source has to do, see `Host::blobs`.
        assert_eq!(ContentHash::of(&bytes), blob.hash);
        Ok(bytes)
    }
}

impl BlobSink for Pack {
    fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
        let offset = self.end.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        assert_eq!(write_at(&self.file, bytes, offset).unwrap(), bytes.len());
        self.places.write().unwrap().insert(*blob, offset);
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        self.file.sync_data().map_err(|e| Error::internal(e.to_string()))
    }
}

impl Drop for Pack {
    fn drop(&mut self) {
        // Windows deletes it once the handle is closed as well.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The usual timeouts instead of the short ones for tests, because a disk may
/// be busy for seconds.
fn patient() -> Settings {
    let usual = Settings::default();
    Settings { request_timeout: usual.request_timeout, stall_timeout: usual.stall_timeout, ..settings() }
}

fn run(label: &str, publishers: u64, source: Arc<dyn BlobSource>, landing: Arc<dyn LandingStore>, refs: &[BlobRef]) {
    let receiver = Device::with(900, patient());
    let collection = CollectionId::new();
    let peers: Vec<Device> = (0..publishers).map(|i| Device::with(901 + i, patient())).collect();
    for peer in &peers {
        peer.share(&receiver, collection, source.clone());
    }
    let ids = peers.iter().map(Device::id).collect();
    let remote = receiver.node.remote_blobs(collection, ids, landing);
    let start = Instant::now();
    remote.prepare(refs, &OpContext::detached()).unwrap();
    let seconds = start.elapsed().as_secs_f64();
    let mib = remote.status().total_bytes as f64 / MIB;
    let wire = receiver.node.traffic().received as f64 / MIB;
    println!("{label}: {mib:.0} MiB in {seconds:.2} s = {:.0} MiB/s ({wire:.0} MiB received)", mib / seconds);
}

#[test]
#[ignore = "moves a gigabyte; only meaningful in release builds"]
fn loopback_throughput() {
    let discard = || Arc::new(Discard::default());
    let (store, refs) = blobs(9, 16 * 1024);
    run("incompressible, 1 peer", 1, store.clone(), discard(), &refs);
    run("incompressible, 3 peers", 3, store, discard(), &refs);

    let text = Arc::new(MemoryBlobs::new());
    let words = random_bytes(5, 4096);
    let refs: Vec<BlobRef> = (0..16 * 1024u32)
        .map(|i| {
            let mut bytes: Vec<u8> = words.iter().cycle().take(BLOB).copied().collect();
            bytes[..4].copy_from_slice(&i.to_le_bytes());
            text.insert(bytes)
        })
        .collect();
    run("compressible, 1 peer", 1, text, discard(), &refs);
}

#[test]
#[ignore = "moves a gigabyte through temporary files; only meaningful in release builds"]
fn from_disk_to_disk() {
    let source = Arc::new(Pack::new("source"));
    let refs: Vec<BlobRef> = (0..16 * 1024)
        .map(|i| {
            let bytes = random_bytes(i, BLOB);
            let blob = BlobRef { hash: ContentHash::of(&bytes), len: BLOB as u32 };
            source.put(&blob, &bytes).unwrap();
            blob
        })
        .collect();
    source.flush().unwrap();
    // What the store can do by itself, reading and writing on one thread.
    let copy = Pack::new("copy");
    let start = Instant::now();
    refs.iter().for_each(|blob| copy.put(blob, &source.read(blob).unwrap()).unwrap());
    let written = start.elapsed().as_secs_f64();
    copy.flush().unwrap();
    let flushed = start.elapsed().as_secs_f64();
    println!("plain copy: {:.0} MiB/s, {:.0} MiB/s with flush", 1024.0 / written, 1024.0 / flushed);
    drop(copy);
    let landing = Arc::new(Pack::new("landing"));
    run("disk to disk, 1 peer", 1, source, landing.clone(), &refs);
    assert!(refs.iter().all(|blob| landing.contains(blob)));
}

#[test]
#[ignore = "a million blobs; only meaningful in release builds"]
fn many_small_blobs() {
    let store = Arc::new(MemoryBlobs::new());
    let refs: Vec<BlobRef> = (0..1_000_000u32).map(|i| store.insert(i.to_le_bytes().repeat(25))).collect();
    let start = Instant::now();
    run("a million blobs of 100 bytes", 1, store, Arc::new(Discard::default()), &refs);
    println!("{:.0} blobs/s", refs.len() as f64 / start.elapsed().as_secs_f64());
}

#[test]
#[ignore = "sends this program over a limited link; only meaningful in release builds"]
fn slow_uplink() {
    let store = Arc::new(MemoryBlobs::new());
    let program = std::fs::read(std::env::current_exe().unwrap()).unwrap();
    let refs: Vec<BlobRef> = program.chunks(BLOB).map(|block| store.insert(block)).collect();
    let publisher = Device::with(920, Settings { upload_limit: Some(2 * 1024 * 1024), ..settings() });
    let receiver = Device::with(921, settings());
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], Arc::new(Discard::default()));
    let start = Instant::now();
    remote.prepare(&refs, &OpContext::detached()).unwrap();
    let (total, sent) = (remote.status().total_bytes as f64 / MIB, publisher.node.traffic().sent as f64 / MIB);
    println!("{total:.1} MiB of program at 2 MiB/s: {sent:.2} MiB sent in {:.2} s", start.elapsed().as_secs_f64());
}

/// Forwards datagrams between an IPv4 and an IPv6 address, which cannot reach
/// each other otherwise, and delays them by `delay` in each direction.
fn distant(publisher: SocketAddr, delay: Duration) -> SocketAddr {
    let near = Arc::new(UdpSocket::bind("127.0.0.1:0").unwrap());
    let far = Arc::new(UdpSocket::bind("[::1]:0").unwrap());
    let address = near.local_addr().unwrap();
    let receiver = Arc::new(OnceLock::new());
    let forward =
        move |from: Arc<UdpSocket>, to: Arc<UdpSocket>, target: Arc<OnceLock<SocketAddr>>, learn: Option<_>| {
            let (queue, delayed) = mpsc::channel::<(Instant, Vec<u8>)>();
            std::thread::spawn(move || {
                let mut buffer = [0; 2048];
                loop {
                    // Windows reports errors of earlier sends here.
                    let Ok((length, sender)) = from.recv_from(&mut buffer) else { continue };
                    if let Some(learn) = &learn {
                        let _ = OnceLock::set(learn as &Arc<OnceLock<SocketAddr>>, sender);
                    }
                    if queue.send((Instant::now() + delay, buffer[..length].to_vec())).is_err() {
                        return;
                    }
                }
            });
            std::thread::spawn(move || {
                for (due, datagram) in delayed {
                    std::thread::sleep(due.saturating_duration_since(Instant::now()));
                    let _ = to.send_to(&datagram, target.get().unwrap());
                }
            });
        };
    forward(near.clone(), far.clone(), Arc::new(OnceLock::from(publisher)), Some(receiver.clone()));
    forward(far, near, receiver, None);
    address
}

#[test]
#[ignore = "moves 256 MiB over a simulated long distance; only meaningful in release builds"]
fn long_distance() {
    let (store, refs) = blobs(9, 4 * 1024);
    for milliseconds in [0, 10, 40] {
        let bind = |address: &str| Settings { bind: Some(address.parse().unwrap()), ..settings() };
        let receiver = Device::with(910, bind("127.0.0.1:0"));
        let publisher = Device::with(911, bind("[::1]:0"));
        let collection = CollectionId::new();
        publisher.share(&receiver, collection, store.clone());
        let ((own, _), _) =
            postcard::take_from_bytes::<(Vec<SocketAddr>, Vec<String>)>(&publisher.node.address_hints()[1..])
                .expect("the hints are a version and two lists");
        let proxy = distant(own[0], Duration::from_millis(milliseconds) / 2);
        let hints = postcard::to_extend(&(vec![proxy], Vec::<String>::new()), vec![1]).unwrap();
        receiver.node.add_address(publisher.id(), &hints).unwrap();
        receiver.node.connect(publisher.id()).unwrap();
        let trip = receiver.node.ping(publisher.id()).unwrap();
        let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], Arc::new(Discard::default()));
        let start = Instant::now();
        remote.prepare(&refs, &OpContext::detached()).unwrap();
        let speed = 256.0 / start.elapsed().as_secs_f64();
        println!("{milliseconds} ms added (measured {trip:.1?}): {speed:.0} MiB/s");
    }
}

/// What the parts can do on one thread, to compare with.
#[test]
#[ignore = "only meaningful in release builds"]
fn limits() {
    let noise: Vec<Vec<u8>> = (0..1024).map(|i| random_bytes(i, BLOB)).collect();
    let words = random_bytes(5, 4096);
    let text: Vec<u8> = words.iter().cycle().take(BLOB).copied().collect();
    let speed = |what: &str, work: &dyn Fn(&[u8])| {
        for (kind, blocks) in [("incompressible", &noise), ("compressible", &vec![text.clone(); 1024])] {
            let start = Instant::now();
            (0..8).for_each(|_| blocks.iter().for_each(|block| work(block)));
            println!("{what}, {kind}: {:.0} MiB/s per thread", 8.0 * 64.0 / start.elapsed().as_secs_f64());
        }
    };
    speed("BLAKE3 of 64 KiB blocks", &|block| {
        std::hint::black_box(ContentHash::of(block));
    });
    speed("zstd level 1", &|block| {
        std::hint::black_box(zstd::bulk::compress(block, 1).unwrap());
    });
    let packed = zstd::bulk::compress(&text, 1).unwrap();
    let start = Instant::now();
    (0..8192).for_each(|_| _ = std::hint::black_box(zstd::bulk::decompress(&packed, BLOB).unwrap()));
    println!("zstd unpacking: {:.0} MiB/s per thread", 512.0 / start.elapsed().as_secs_f64());
}

/// The same amount over bare QUIC connections: no protocol, no hashing, no
/// store. This is what the transport allows on this machine.
#[test]
#[ignore = "moves a gigabyte; only meaningful in release builds"]
fn bare_transport() {
    use iroh::endpoint::{QuicTransportConfig, VarInt, presets};
    use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey, TransportAddr};
    const STREAMS: usize = 2;

    async fn endpoint(seed: u8) -> Endpoint {
        let window = VarInt::from_u32(1024 * 1024);
        let transport = QuicTransportConfig::builder().receive_window(window).stream_receive_window(window);
        Endpoint::builder(presets::Minimal)
            .secret_key(SecretKey::from_bytes(&[seed; 32]))
            .relay_mode(RelayMode::Disabled)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .alpns(vec![b"bare".to_vec()])
            .transport_config(transport.send_window(32 * 1024 * 1024).build())
            .bind()
            .await
            .unwrap()
    }

    let (there, here) = (tokio::runtime::Runtime::new().unwrap(), tokio::runtime::Runtime::new().unwrap());
    for connections in [1, 4] {
        let blocks = 1024 / connections / STREAMS;
        let server = there.block_on(endpoint(1));
        let address = EndpointAddr::from_parts(server.id(), server.bound_sockets().into_iter().map(TransportAddr::Ip));
        there.spawn(async move {
            while let Some(incoming) = server.accept().await {
                let connection = incoming.await.unwrap();
                tokio::spawn(async move {
                    while let Ok((mut send, mut recv)) = connection.accept_bi().await {
                        tokio::spawn(async move {
                            recv.read_to_end(8).await.unwrap();
                            for _ in 0..blocks {
                                send.write_chunk(vec![7; 1024 * 1024].into()).await.unwrap();
                            }
                            send.finish().unwrap();
                            let _ = send.stopped().await;
                        });
                    }
                });
            }
        });
        let seconds = here.block_on(async {
            let client = endpoint(2).await;
            let mut open = Vec::new();
            for _ in 0..connections {
                open.push(client.connect(address.clone(), b"bare").await.unwrap());
            }
            let start = Instant::now();
            let mut transfers = tokio::task::JoinSet::new();
            for connection in open.iter().flat_map(|c| [c.clone(), c.clone()]) {
                transfers.spawn(async move {
                    let (mut send, mut recv) = connection.open_bi().await.unwrap();
                    send.write_all(b"go").await.unwrap();
                    send.finish().unwrap();
                    let mut buffer = vec![0; 256 * 1024];
                    let mut total = 0;
                    while let Some(read) = recv.read(&mut buffer).await.unwrap() {
                        total += read;
                    }
                    assert_eq!(total, blocks * 1024 * 1024);
                });
            }
            transfers.join_all().await;
            start.elapsed().as_secs_f64()
        });
        println!("bare transport, {connections} connection(s): {:.0} MiB/s", 1024.0 / seconds);
    }
}
