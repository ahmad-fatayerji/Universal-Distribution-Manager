//! A token bucket shared by all transfers in one direction.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use tokio::time::Instant;

/// Limits a byte rate and counts what passed. A rate of zero means unlimited.
pub(crate) struct RateLimiter {
    rate: AtomicU64,
    total: AtomicU64,
    /// Whoever holds this waits for tokens; everybody else waits behind it in
    /// order of arrival, so that no transfer starves next to busier ones.
    turn: tokio::sync::Mutex<()>,
    bucket: Mutex<Bucket>,
}

struct Bucket {
    /// May be negative: a caller takes its whole amount and later callers wait.
    tokens: f64,
    filled: Instant,
}

impl Bucket {
    fn refill(&mut self, rate: f64) {
        let now = Instant::now();
        // Enough to make up for a coarse system timer, too little to notice.
        let burst = rate / 20.0 + 1024.0;
        self.tokens = (self.tokens + now.duration_since(self.filled).as_secs_f64() * rate).min(burst);
        self.filled = now;
    }
}

impl RateLimiter {
    pub(crate) fn new(rate: Option<u64>) -> Self {
        Self {
            rate: AtomicU64::new(rate.unwrap_or(0)),
            total: AtomicU64::new(0),
            turn: tokio::sync::Mutex::default(),
            bucket: Mutex::new(Bucket { tokens: 0.0, filled: Instant::now() }),
        }
    }

    pub(crate) fn set_rate(&self, rate: Option<u64>) {
        self.rate.store(rate.unwrap_or(0), Ordering::Relaxed);
    }

    pub(crate) fn rate(&self) -> Option<u64> {
        Some(self.rate.load(Ordering::Relaxed)).filter(|&rate| rate > 0)
    }

    /// Bytes that have passed so far.
    pub(crate) fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    /// The most to take at once: many transfers sharing a low limit still each
    /// move something every few seconds, and so do not look dead to the peer.
    pub(crate) fn piece(&self) -> usize {
        self.rate().map_or(64 * 1024, |rate| (rate / 32).clamp(1024, 64 * 1024) as usize)
    }

    /// Waits until `bytes` more may pass.
    pub(crate) async fn take(&self, bytes: usize) {
        if self.rate().is_some() {
            let _turn = self.turn.lock().await;
            while let Some(wait) = self.try_take(bytes) {
                tokio::time::sleep(wait).await;
            }
        }
        self.total.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    /// Lets `bytes` pass at once; later content waits for it instead. For
    /// requests and small answers, without which nothing else would move.
    pub(crate) fn charge(&self, bytes: usize) {
        self.total.fetch_add(bytes as u64, Ordering::Relaxed);
        if let Some(rate) = self.rate() {
            let rate = rate as f64;
            let mut bucket = self.bucket.lock();
            bucket.refill(rate);
            // The debt is limited so that content never pauses for long.
            bucket.tokens = (bucket.tokens - bytes as f64).max(-2.0 * rate);
        }
    }

    /// Takes the bytes, or tells how long to wait before trying again.
    fn try_take(&self, bytes: usize) -> Option<Duration> {
        let rate = self.rate()? as f64;
        let mut bucket = self.bucket.lock();
        bucket.refill(rate);
        if bucket.tokens > 0.0 {
            bucket.tokens -= bytes as f64;
            return None;
        }
        // Bounded so that a raised limit takes effect soon.
        Some(Duration::from_secs_f64((-bucket.tokens / rate).clamp(0.001, 0.2)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn holds_the_rate_and_can_be_lifted() {
        let limiter = RateLimiter::new(Some(1_000_000));
        let start = Instant::now();
        for _ in 0..40 {
            limiter.take(100_000).await;
        }
        let seconds = start.elapsed().as_secs_f64();
        assert!((3.5..4.5).contains(&seconds), "{seconds}");
        limiter.set_rate(None);
        let start = Instant::now();
        limiter.take(100_000_000).await;
        assert_eq!(start.elapsed(), Duration::ZERO);
        assert_eq!(limiter.total(), 104_000_000);
    }

    #[tokio::test(start_paused = true)]
    async fn a_raised_limit_applies_to_those_already_waiting() {
        let limiter = Arc::new(RateLimiter::new(Some(1000)));
        limiter.take(1_000_000).await;
        let waiting = tokio::spawn({
            let limiter = limiter.clone();
            async move { limiter.take(1).await }
        });
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!waiting.is_finished());
        limiter.set_rate(Some(100_000_000));
        tokio::time::timeout(Duration::from_secs(1), waiting).await.unwrap().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn transfers_share_a_low_limit_evenly() {
        let limiter = Arc::new(RateLimiter::new(Some(50_000)));
        let longest = Arc::new(Mutex::new(Duration::ZERO));
        let transfers: Vec<_> = (0..40)
            .map(|_| {
                let (limiter, longest) = (limiter.clone(), longest.clone());
                tokio::spawn(async move {
                    for _ in 0..10 {
                        let start = Instant::now();
                        limiter.take(limiter.piece()).await;
                        let mut longest = longest.lock();
                        *longest = start.elapsed().max(*longest);
                    }
                })
            })
            .collect();
        for transfer in transfers {
            transfer.await.unwrap();
        }
        // 40 transfers of 1.5 KB at 50 KB/s: each has its turn every 1.3 s.
        assert!(*longest.lock() < Duration::from_secs(3), "{longest:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn control_messages_do_not_wait_but_are_paid_for() {
        let limiter = RateLimiter::new(Some(1_000_000));
        limiter.take(1_000_000).await;
        limiter.charge(100_000_000);
        let start = Instant::now();
        limiter.take(1).await;
        let seconds = start.elapsed().as_secs_f64();
        assert!((1.5..2.5).contains(&seconds), "{seconds}");
    }
}
