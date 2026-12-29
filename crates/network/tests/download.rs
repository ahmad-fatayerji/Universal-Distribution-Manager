//! Multi-source download: partial holders, failures, resume, pause and limits.

mod support;

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use support::*;
use udm_core::{
    BlobRef, BlobSource, CancelToken, CollectionId, DeviceId, ErrorKind, MemoryBlobs, OpContext, Progress, Result,
};
use udm_network::{ConnectionState, Event, Settings};

fn limited(download: u64) -> Settings {
    Settings { download_limit: Some(download), ..settings() }
}

/// A context that runs `then` once, as soon as `after` bytes are done.
fn trigger(after: u64, then: impl Fn(&CancelToken) + Send + Sync + 'static) -> OpContext {
    let cancel = CancelToken::new();
    let (token, fired) = (cancel.clone(), AtomicBool::new(false));
    let sink = move |p: Progress| {
        if p.done_bytes >= after && !fired.swap(true, Ordering::SeqCst) {
            then(&token);
        }
    };
    OpContext::new(Arc::new(sink), cancel)
}

#[test]
fn three_partial_holders_complete_the_target_together() {
    let receiver = Device::new(10);
    let holders: Vec<Device> = (11..14).map(Device::new).collect();
    let (store, refs) = blobs(10, 90);
    let collection = CollectionId::new();
    for (i, holder) in holders.iter().enumerate() {
        let mut source = Partial::new(store.clone());
        // Each has its own third and shares some with the next.
        source.only =
            Some(refs.iter().enumerate().filter(|(n, _)| n % 3 == i || n % 7 == i).map(|(_, b)| *b).collect());
        holder.share(&receiver, collection, Arc::new(source));
    }
    let landing = Arc::new(MemoryBlobs::new());
    let peers = holders.iter().map(Device::id).collect();
    let remote = receiver.node.remote_blobs(collection, peers, landing.clone());
    remote.prepare(&refs, &OpContext::detached()).unwrap();
    assert_landed(&*landing, &refs);
    assert!(holders.iter().all(|h| h.node.traffic().sent >= 20 * BLOB as u64));
}

#[test]
fn others_finish_when_the_publisher_goes_offline() {
    let receiver = Device::with(20, limited(4_000_000));
    let publisher = Arc::new(Device::new(21));
    let friend = Device::new(22);
    let (store, refs) = blobs(20, 96);
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store.clone());
    friend.share(&receiver, collection, store);
    let landing = Arc::new(MemoryBlobs::new());
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id(), friend.id()], landing.clone());
    let gone = publisher.clone();
    let ctx = trigger(1_000_000, move |_| {
        let gone = gone.clone();
        std::thread::spawn(move || gone.node.stop());
    });
    remote.prepare(&refs, &ctx).unwrap();
    assert_landed(&*landing, &refs);
}

#[test]
fn a_cancelled_download_resumes_with_only_the_rest() {
    let receiver = Device::with(30, limited(4_000_000));
    let publisher = Device::new(31);
    let (store, refs) = blobs(30, 64);
    let total = (refs.len() * BLOB) as u64;
    let collection = CollectionId::new();
    // Or everything could be here before the cancelling is noticed.
    let mut source = Partial::new(store.clone());
    source.only = Some(refs[..48].iter().copied().collect());
    publisher.share(&receiver, collection, Arc::new(source));
    let landing = Arc::new(MemoryBlobs::new());

    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    let ctx = trigger(total / 2, CancelToken::cancel);
    assert_eq!(remote.prepare(&refs, &ctx).unwrap_err().kind(), ErrorKind::Cancelled);
    let landed = landing.len();
    assert!(landed >= refs.len() / 2 && landed < refs.len(), "{landed}");

    std::thread::sleep(Duration::from_millis(300));
    let landed = landing.len();
    let before = receiver.node.traffic().received;
    receiver.node.set_limits(None, None);
    publisher.share(&receiver, collection, store);
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    remote.prepare(&refs, &OpContext::detached()).unwrap();
    assert_landed(&*landing, &refs);
    let again = receiver.node.traffic().received - before;
    let rest = ((refs.len() - landed) * BLOB) as u64;
    assert!(again < rest + 64 * 1024, "{again} received for {rest} missing");
}

/// Reads nothing before a device was told that `liar` is refused.
struct Afterwards {
    inner: Arc<MemoryBlobs>,
    told: Arc<TestHost>,
    liar: DeviceId,
}

impl BlobSource for Afterwards {
    fn contains(&self, blob: &BlobRef) -> bool {
        self.inner.contains(blob)
    }
    fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
        while !self.told.events.read().unwrap().contains(&Event::Refused(self.liar)) {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.inner.read(blob)
    }
}

#[test]
fn a_peer_sending_wrong_bytes_is_dropped_and_another_delivers() {
    let receiver = Device::with(40, Settings { ban_after: 1, ..settings() });
    let liar = Device::new(41);
    let honest = Device::new(42);
    let (store, refs) = blobs(40, 160);
    let collection = CollectionId::new();
    let mut lying = Partial::new(store.clone());
    lying.lie = true;
    liar.share(&receiver, collection, Arc::new(lying));
    // Or everything could be here before the other one gets to lie.
    let source = Afterwards { inner: store, told: receiver.host.clone(), liar: liar.id() };
    honest.share(&receiver, collection, Arc::new(source));
    let landing = Arc::new(MemoryBlobs::new());
    let remote = receiver.node.remote_blobs(collection, vec![liar.id(), honest.id()], landing.clone());
    remote.prepare(&refs, &OpContext::detached()).unwrap();
    assert_landed(&*landing, &refs);
    assert_eq!(receiver.node.ping(liar.id()).unwrap_err().kind(), ErrorKind::Unauthorized);
}

#[test]
fn nobody_having_a_blob_is_reported_after_waiting() {
    let (receiver, publisher) = (Device::new(50), Device::new(51));
    let hasty = Device::with(52, hasty());
    let (store, refs) = blobs(50, 8);
    let collection = CollectionId::new();
    let mut source = Partial::new(store);
    source.only = Some(refs[..5].iter().copied().collect::<HashSet<_>>());
    let source = Arc::new(source);
    publisher.share(&receiver, collection, source.clone());
    publisher.share(&hasty, collection, source);
    let landing = Arc::new(MemoryBlobs::new());
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    let ctx = trigger(5 * BLOB as u64, CancelToken::cancel);
    assert_eq!(remote.prepare(&refs, &ctx).unwrap_err().kind(), ErrorKind::Cancelled);
    let remote = hasty.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    let start = Instant::now();
    let error = remote.prepare(&refs, &OpContext::detached()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingData);
    assert!(start.elapsed() >= Duration::from_secs(1));
    assert_eq!(landing.len(), 5, "what was available is kept");
}

#[test]
fn a_paused_download_waits_and_then_completes() {
    let (receiver, publisher) = (Device::new(60), Device::new(61));
    let (store, refs) = blobs(60, 16);
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    let landing = Arc::new(MemoryBlobs::new());
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    let pause = remote.pause_token();
    pause.pause();
    std::thread::scope(|scope| {
        let download = scope.spawn(|| remote.prepare(&refs, &OpContext::detached()));
        std::thread::sleep(Duration::from_millis(500));
        assert!(!download.is_finished() && landing.is_empty());
        pause.resume();
        download.join().unwrap().unwrap();
    });
    assert_landed(&*landing, &refs);
}

#[test]
fn rate_limits_hold_in_both_directions() {
    let collection = CollectionId::new();
    let (store, refs) = blobs(70, 48); // 3 MiB
    for (seed, upload, download) in [(70, Some(2_000_000), None), (72, None, Some(2_000_000))] {
        let publisher = Device::with(seed, Settings { upload_limit: upload, ..settings() });
        let receiver = Device::with(seed + 1, Settings { download_limit: download, ..settings() });
        publisher.share(&receiver, collection, store.clone());
        let seconds = || {
            let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
            let start = Instant::now();
            remote.prepare(&refs, &OpContext::detached()).unwrap();
            assert!(remote.contains(&refs[0]));
            let seconds = start.elapsed().as_secs_f64();
            // 3 MiB at 2 MB/s is 1.57 s. Nothing makes it faster.
            assert!(seconds >= 1.3, "upload {upload:?} download {download:?}: {seconds}");
            seconds
        };
        // This computer can make it slower, but not every time.
        assert!((0..4).any(|_| seconds() < 15.0), "upload {upload:?} download {download:?}");
    }
}

#[test]
fn a_raised_limit_applies_to_a_running_download() {
    let receiver = Device::with(74, limited(20_000));
    let publisher = Device::new(75);
    let (store, refs) = blobs(74, 64); // 210 s at that rate
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], Arc::new(MemoryBlobs::new()));
    std::thread::scope(|scope| {
        let download = scope.spawn(|| remote.prepare(&refs, &OpContext::detached()));
        std::thread::sleep(Duration::from_millis(500));
        assert!(!download.is_finished());
        receiver.node.set_limits(None, None);
        let start = Instant::now();
        download.join().unwrap().unwrap();
        assert!(start.elapsed() < Duration::from_secs(100), "{:?}", start.elapsed());
    });
}

#[test]
fn a_very_low_limit_is_slow_but_works() {
    // The block takes 13 seconds, longer than a request may stand still. That is
    // much, or it would also be given up when this computer is busy.
    let idle = Duration::from_secs(10);
    let short = Settings { request_timeout: idle, ..settings() };
    let collection = CollectionId::new();
    let (store, refs) = blobs(76, 1);
    let try_with = |seed, upload, download| {
        let publisher = Device::with(seed, Settings { upload_limit: upload, ..short.clone() });
        let receiver = Device::with(seed + 1, Settings { download_limit: download, ..short.clone() });
        publisher.share(&receiver, collection, store.clone());
        let landing = Arc::new(MemoryBlobs::new());
        let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
        let start = Instant::now();
        remote.prepare(&refs, &OpContext::detached()).unwrap();
        let took = start.elapsed();
        assert!(took > idle && took < 6 * idle, "upload {upload:?} download {download:?}: {took:?}");
        // It was not given up and started again.
        let received = receiver.node.traffic().received;
        assert!(received < BLOB as u64 * 5 / 4, "{received} received for {BLOB}");
    };
    std::thread::scope(|scope| {
        scope.spawn(|| try_with(76, Some(5_000), None));
        scope.spawn(|| try_with(78, None, Some(5_000)));
    });
}

#[test]
fn devices_meet_over_ipv6() {
    let six = || Settings { bind: Some("[::1]:0".parse().unwrap()), ..settings() };
    let (receiver, publisher) = (Device::with(94, six()), Device::with(95, six()));
    let (store, refs) = blobs(94, 8);
    let collection = CollectionId::new();
    publisher.share(&receiver, collection, store);
    let landing = Arc::new(MemoryBlobs::new());
    let remote = receiver.node.remote_blobs(collection, vec![publisher.id()], landing.clone());
    remote.prepare(&refs, &OpContext::detached()).unwrap();
    assert_landed(&*landing, &refs);
    assert_eq!(receiver.node.connection_state(publisher.id()), ConnectionState::Direct);
}

/// How many copies a publisher with that upload limit has to send until three
/// receivers have everything.
fn copies_for_three(upload_limit: u64) -> f64 {
    let publisher = Device::with(80, Settings { upload_limit: Some(upload_limit), ..settings() });
    let receivers: Vec<Device> = (81..84).map(Device::new).collect();
    let (store, refs) = blobs(80, 640); // 40 MiB
    let collection = CollectionId::new();
    let landings: Vec<_> = receivers.iter().map(|_| Arc::new(MemoryBlobs::new())).collect();
    for (receiver, landing) in receivers.iter().zip(&landings) {
        publisher.share(receiver, collection, store.clone());
        for other in receivers.iter().filter(|other| other.id() != receiver.id()) {
            receiver.share(other, collection, landing.clone());
        }
    }
    std::thread::scope(|scope| {
        for (receiver, landing) in receivers.iter().zip(&landings) {
            let others = receivers.iter().filter(|other| other.id() != receiver.id());
            let peers = others.chain([&publisher]).map(Device::id).collect();
            let remote = receiver.node.remote_blobs(collection, peers, landing.clone());
            let refs = &refs;
            scope.spawn(move || remote.prepare(refs, &OpContext::detached()).unwrap());
        }
    });
    landings.iter().for_each(|landing| assert_landed(&**landing, &refs));
    let copies = publisher.node.traffic().sent as f64 / (refs.len() * BLOB) as f64;
    println!("the publisher sent {copies:.2} copies to 3 receivers at {upload_limit} bytes per second");
    copies
}

#[test]
fn receivers_of_the_same_version_relieve_the_publisher() {
    // The publisher is the bottleneck, as on a home connection. On a busy
    // computer the receivers may be so late to ask each other that it is not,
    // so it becomes slower. It would always be three copies if they did not
    // help each other.
    assert!([16_000_000, 8_000_000, 4_000_000].into_iter().any(|limit| copies_for_three(limit) < 2.5));
}
