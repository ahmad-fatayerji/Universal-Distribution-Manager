//! Unpacked blocks shared between threads.

use std::sync::{Arc, Mutex, PoisonError};

use udm_core::Result;

/// `None` until the block has been unpacked.
type Slot = Mutex<Option<Arc<Vec<u8>>>>;

/// Keeps the most recently used blocks, so that reading the blobs of a block
/// costs one unpacking, no matter how many threads read side by side.
pub(crate) struct BlockCache {
    capacity: usize,
    /// Number, size and content of each block, the most recently used last.
    blocks: Mutex<Vec<(u32, usize, Arc<Slot>)>>,
}

impl BlockCache {
    pub fn new(capacity: usize) -> Self {
        Self { capacity, blocks: Mutex::default() }
    }

    /// The block `number` of `size` bytes, from `load` if it is not kept.
    /// Threads that want the same block wait for the one that loads it, and are
    /// the only ones that wait. A failure is not remembered.
    pub fn get(&self, number: u32, size: usize, load: impl FnOnce() -> Result<Vec<u8>>) -> Result<Arc<Vec<u8>>> {
        let slot = self.slot(number, size);
        let mut content = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = &*content {
            return Ok(found.clone());
        }
        let loaded = Arc::new(load()?);
        *content = Some(loaded.clone());
        Ok(loaded)
    }

    fn slot(&self, number: u32, size: usize) -> Arc<Slot> {
        let mut blocks = self.blocks.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = match blocks.iter().rposition(|(n, ..)| *n == number) {
            Some(at) => blocks.remove(at),
            None => (number, size, Arc::default()),
        };
        let slot = entry.2.clone();
        blocks.push(entry);
        let mut held: usize = blocks.iter().map(|(_, size, _)| size).sum();
        while held > self.capacity && blocks.len() > 1 {
            held -= blocks.remove(0).1;
        }
        slot
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use udm_core::{Error, ErrorKind};

    use super::*;

    #[test]
    fn a_block_is_loaded_once_by_threads_that_want_it_together() {
        let (cache, loads, start) = (BlockCache::new(100), AtomicUsize::new(0), Barrier::new(8));
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    let load = || {
                        loads.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(20));
                        Ok(vec![7; 10])
                    };
                    assert_eq!(*cache.get(3, 10, load).unwrap(), [7; 10]);
                });
            }
        });
        assert_eq!(loads.into_inner(), 1);
    }

    #[test]
    fn the_least_recently_used_block_is_dropped_first() {
        let cache = BlockCache::new(30);
        let loads = AtomicUsize::new(0);
        let get = |number| {
            let before = loads.load(Ordering::SeqCst);
            let load = || {
                loads.fetch_add(1, Ordering::SeqCst);
                Ok(vec![number as u8; 10])
            };
            assert_eq!(*cache.get(number, 10, load).unwrap(), [number as u8; 10]);
            loads.load(Ordering::SeqCst) > before
        };
        assert!(get(1) && get(2) && get(3));
        assert!(!get(1));
        assert!(get(4), "takes the place of 2");
        assert!(!get(1) && !get(3) && get(2));
        // A block larger than the cache is served all the same.
        assert_eq!(cache.get(9, 1000, || Ok(vec![0; 1000])).unwrap().len(), 1000);
    }

    #[test]
    fn a_failure_is_tried_again() {
        let cache = BlockCache::new(30);
        let error = cache.get(1, 1, || Err(Error::malformed("no"))).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed);
        assert_eq!(*cache.get(1, 1, || Ok(vec![5])).unwrap(), [5]);
    }
}
