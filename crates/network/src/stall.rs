//! Deciding when a download has waited long enough for its peers.

use std::time::Duration;

use tokio::time::Instant;

/// The most that counts between two looks, which are meant to follow each
/// other within milliseconds. Whatever is longer says something about this
/// computer, which was asleep or busy, and nothing about the peers.
const LONGEST_STEP: Duration = Duration::from_millis(200);

/// How long a download has waited in vain.
pub(crate) struct Patience {
    limit: Duration,
    waited: Duration,
    looked: Instant,
}

impl Patience {
    pub(crate) fn new(limit: Duration) -> Self {
        Self { limit, waited: Duration::ZERO, looked: Instant::now() }
    }

    /// Says whether it is over. To be asked all the time; `excused` tells that
    /// something arrived since the last time or that the peers are not what the
    /// download waits for.
    pub(crate) fn is_over(&mut self, excused: bool) -> bool {
        let now = Instant::now();
        let step = now.duration_since(self.looked).min(LONGEST_STEP);
        self.looked = now;
        self.waited = if excused { Duration::ZERO } else { self.waited + step };
        self.waited >= self.limit
    }
}

/// Whole downloads in virtual time, so that nothing depends on how busy the
/// computer is that runs the tests. Their only peer cannot be reached; what
/// would come from it is handed in.
#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::{Receiver, Sender, channel};

    use parking_lot::Mutex;
    use udm_core::testkit::random_bytes;
    use udm_core::{BlobRef, BlobSink, BlobSource, CollectionId, ErrorKind, MemoryBlobs, OpContext, Result};

    use super::*;
    use crate::download::{Job, RemoteBlobs, supervise};
    use crate::drive::Batch;
    use crate::peers::device_id;
    use crate::receive;
    use crate::schedule::Taken;
    use crate::tests::{node_with, settings};
    use crate::wire::{ITEM_RAW, item_header};
    use crate::{LandingStore, Settings};

    const LIMIT: Duration = Duration::from_secs(3);

    /// A disk that begins and finishes writing when told.
    struct Disk {
        blobs: MemoryBlobs,
        writing: Mutex<Sender<()>>,
        go_on: Mutex<Receiver<()>>,
    }

    impl Disk {
        fn write(&self) {
            let _ = self.writing.lock().send(());
            let _ = self.go_on.lock().recv();
        }
    }

    impl BlobSource for Disk {
        fn contains(&self, blob: &BlobRef) -> bool {
            self.blobs.contains(blob)
        }
        fn read(&self, blob: &BlobRef) -> Result<Vec<u8>> {
            self.blobs.read(blob)
        }
    }

    impl BlobSink for Disk {
        fn put(&self, blob: &BlobRef, bytes: &[u8]) -> Result<()> {
            self.write();
            self.blobs.put(blob, bytes)
        }
        fn flush(&self) -> Result<()> {
            self.write();
            Ok(())
        }
    }

    /// Lets virtual time pass in the steps in which a download looks around.
    async fn pass(time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            tokio::time::advance(Duration::from_millis(10)).await;
        }
    }

    /// A download of two blobs goes on during `meanwhile` and is given up at
    /// the usual time after that.
    fn outlasts(store: Arc<dyn LandingStore>, meanwhile: impl AsyncFnOnce(&RemoteBlobs, &Arc<Job>, &[Vec<u8>])) {
        let node = node_with(Settings { stall_timeout: LIMIT, ..settings() }, Arc::default());
        let away = [device_id(iroh::SecretKey::from_bytes(&[2; 32]).public())];
        let content = [random_bytes(1, 5000), random_bytes(2, 5000)];
        let wanted = content.iter().map(|bytes| MemoryBlobs::new().insert(bytes.clone())).collect();
        let remote = node.remote_blobs(CollectionId::new(), away.to_vec(), store);
        let job = remote.job(wanted);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().start_paused(true).build().unwrap();
        runtime.block_on(async {
            let (status, ctx) = (Mutex::default(), OpContext::detached());
            let download = supervise(job.clone(), &away, &status, Default::default(), &ctx);
            tokio::pin!(download);
            tokio::select! {
                biased;
                result = &mut download => panic!("it ended too early: {result:?}"),
                () = meanwhile(&remote, &job, &content) => {}
            }
            let start = Instant::now();
            let result = tokio::time::timeout(2 * LIMIT, download).await.expect("it is given up in time");
            assert_eq!(result.unwrap_err().kind(), ErrorKind::MissingData);
            assert!(start.elapsed() > LIMIT / 2, "{:?}", start.elapsed());
        });
    }

    #[test]
    fn a_slow_disk_is_not_the_peers_fault() {
        let ((writing, begun), (go_on, wait)) = (channel(), channel());
        let disk = Arc::new(Disk { blobs: MemoryBlobs::new(), writing: Mutex::new(writing), go_on: Mutex::new(wait) });
        outlasts(disk.clone(), async move |_, job, content| {
            let batch = Batch::new(job.clone(), 0, Taken { id: 0, blobs: vec![0] });
            let answer = [item_header(ITEM_RAW, content[0].len()).to_vec(), content[0].clone()].concat();
            let storing = tokio::spawn(async move { receive::arrived(&batch, answer).await.is_ok() });
            while begun.try_recv().is_err() {
                assert!(!storing.is_finished(), "nothing was stored");
                tokio::task::yield_now().await;
            }
            pass(LIMIT * 5).await;
            go_on.send(()).unwrap();
            assert!(storing.await.unwrap());
            // Then it takes as long to make sure that it is stored safely.
            for _ in 0..1000 {
                if begun.try_recv().is_ok() {
                    pass(LIMIT * 5).await;
                    return go_on.send(()).unwrap();
                }
                job.touch();
                pass(Duration::from_millis(10)).await;
            }
            panic!("what arrived is not flushed");
        });
        assert_eq!(disk.blobs.len(), 1, "what arrived is kept");
    }

    #[test]
    fn a_pause_does_not_count() {
        outlasts(Arc::new(MemoryBlobs::new()), async |remote, _, _| {
            remote.pause_token().pause();
            pass(LIMIT * 5).await;
            remote.pause_token().resume();
        });
    }

    #[test]
    fn whatever_arrives_begins_the_wait_anew() {
        outlasts(Arc::new(MemoryBlobs::new()), async |_, job, _| {
            for _ in 0..5 {
                pass(LIMIT * 2 / 3).await;
                job.touch();
            }
        });
    }

    #[test]
    fn a_peer_that_turns_up_late_gets_its_time() {
        outlasts(Arc::new(MemoryBlobs::new()), async |_, job, _| {
            pass(LIMIT * 2 / 3).await;
            job.offered(0, &[0], 1, &[1]);
            pass(LIMIT * 2 / 3).await;
            job.touch();
        });
    }

    #[test]
    fn a_computer_that_slept_does_not_blame_the_peers() {
        outlasts(Arc::new(MemoryBlobs::new()), async |_, _, _| {
            pass(LIMIT / 6).await;
            for _ in 0..3 {
                tokio::time::advance(Duration::from_secs(3600)).await;
                pass(LIMIT / 60).await;
            }
        });
    }
}
