//! Limits the download and upload speed.

use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

/// How much may go out at once; at least one block of 16 KiB
const MIN_BURST: f64 = 16_384.0;

/// A token bucket. Without a limit it lets everything through.
pub struct Limiter {
    /// Bytes per second, 0 for no limit
    rate: f64,
    bucket: Mutex<Bucket>,
    /// Those who wait stand in line, and only the first has taken anything
    turn: tokio::sync::Mutex<()>,
}

struct Bucket {
    bytes: f64,
    filled: Instant,
}

impl Limiter {
    /// `rate` is in KB/s as in the settings; 0 and less mean no limit.
    pub fn new(rate: i64) -> Self {
        let rate = rate.max(0) as f64 * 1024.0;
        Self { rate, bucket: Mutex::new(Bucket { bytes: rate.max(MIN_BURST), filled: Instant::now() }), turn: tokio::sync::Mutex::default() }
    }

    pub fn is_unlimited(&self) -> bool {
        self.rate == 0.0
    }

    /// Takes the bytes and returns how long to wait before using them.
    pub fn take(&self, bytes: u64) -> Duration {
        if self.is_unlimited() {
            return Duration::ZERO;
        }
        let mut bucket = self.bucket.lock().unwrap();
        let now = Instant::now();
        let gained = now.duration_since(bucket.filled).as_secs_f64() * self.rate;
        bucket.bytes = (bucket.bytes + gained).min(self.rate.max(MIN_BURST)) - bytes as f64;
        bucket.filled = now;
        Duration::from_secs_f64((-bucket.bytes / self.rate).max(0.0))
    }

    /// Takes `bytes` and waits until they may be transferred. Who leaves before that takes nothing.
    pub async fn wait_for(&self, bytes: u64) {
        if self.is_unlimited() {
            return;
        }
        let _turn = self.turn.lock().await;
        let pause = self.take(bytes);
        // even an empty sleep takes a millisecond, which would limit a connection to 10 MB/s
        if !pause.is_zero() {
            let mut taken = Taken { limiter: self, bytes };
            tokio::time::sleep(pause).await;
            taken.bytes = 0;
        }
    }

    /// Gives back bytes that were not used.
    pub fn give_back(&self, bytes: u64) {
        self.bucket.lock().unwrap().bytes += bytes as f64;
    }
}

/// Gives back what was taken for nothing
struct Taken<'a> {
    limiter: &'a Limiter,
    bytes: u64,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        self.limiter.give_back(self.bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn the_speed_stays_below_the_limit() {
        let limiter = Limiter::new(100);
        let start = Instant::now();
        for _ in 0..100 {
            tokio::time::sleep(limiter.take(16 << 10)).await;
        }
        let seconds = start.elapsed().as_secs_f64();
        assert!((14.5..16.5).contains(&seconds), "1600 KB at 100 KB/s took {seconds} s");
        limiter.give_back(100 << 10);
        assert_eq!(limiter.take(16 << 10), Duration::ZERO);
        assert_eq!(Limiter::new(0).take(u64::MAX), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn who_does_not_wait_until_the_end_takes_nothing() {
        let limiter = Limiter::new(64);
        limiter.wait_for(64 << 10).await;
        for _ in 0..25 {
            assert!(tokio::time::timeout(Duration::from_millis(1), limiter.wait_for(64 << 10)).await.is_err());
        }
        assert!(limiter.take(64 << 10) <= Duration::from_secs(1));
    }
}
