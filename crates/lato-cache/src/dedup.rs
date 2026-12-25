//! Concurrent in-flight request deduplication (single-flight coalescing).
//!
//! Uses `tokio::sync::watch` so follower wakeups are strictly race-free even if the
//! leader finishes before a follower begins awaiting completion.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// Coordinates concurrent identical requests by cache key.
#[derive(Debug, Clone, Default)]
pub struct InFlightDeduplicator {
    flights: Arc<Mutex<HashMap<String, watch::Receiver<bool>>>>,
}

/// Outcome of attempting to acquire leadership for a cache key.
#[derive(Debug)]
pub enum FlightRole {
    /// Caller is the leader and must execute the upstream call, then drop/complete the guard.
    Leader(LeaderGuard),
    /// Another task is already executing the same key; await `wait()` then re-check the cache.
    Follower(FlightWaiter),
}

/// Wait handle held by a follower task.
#[derive(Debug, Clone)]
pub struct FlightWaiter {
    rx: watch::Receiver<bool>,
}

impl FlightWaiter {
    /// Wait until the leader finishes (successfully or with an error/drop).
    /// Returns immediately if the leader has already completed.
    pub async fn wait(&mut self) {
        let _ = self.rx.wait_for(|done| *done).await;
    }
}

/// RAII guard held by the leader task. Automatically removes the in-flight entry and
/// signals all followers on drop (including error or panic paths).
#[derive(Debug)]
pub struct LeaderGuard {
    key: String,
    flights: Arc<Mutex<HashMap<String, watch::Receiver<bool>>>>,
    tx: watch::Sender<bool>,
}

impl Drop for LeaderGuard {
    fn drop(&mut self) {
        if let Ok(mut flights) = self.flights.lock() {
            flights.remove(&self.key);
        }
        let _ = self.tx.send(true);
    }
}

impl InFlightDeduplicator {
    /// Create a new empty deduplicator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Acquire leadership for `cache_key`, or receive a waiter for the in-flight leader.
    pub fn acquire(&self, cache_key: &str) -> FlightRole {
        let mut flights = self
            .flights
            .lock()
            .expect("in-flight deduplicator mutex poisoned");
        if let Some(rx) = flights.get(cache_key)
            && !*rx.borrow()
        {
            return FlightRole::Follower(FlightWaiter { rx: rx.clone() });
        }
        let (tx, rx) = watch::channel(false);
        flights.insert(cache_key.to_owned(), rx);
        FlightRole::Leader(LeaderGuard {
            key: cache_key.to_owned(),
            flights: self.flights.clone(),
            tx,
        })
    }

    /// Number of currently active in-flight keys.
    pub fn active_count(&self) -> usize {
        self.flights.lock().map(|m| m.len()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn coalesces_concurrent_requests_without_lost_wakeups() {
        let dedup = InFlightDeduplicator::new();
        let leaders = Arc::new(AtomicUsize::new(0));
        let followers = Arc::new(AtomicUsize::new(0));

        let guard = match dedup.acquire("abc") {
            FlightRole::Leader(g) => {
                leaders.fetch_add(1, Ordering::SeqCst);
                g
            }
            FlightRole::Follower(_) => panic!("first caller must be leader"),
        };

        let mut waiters = Vec::new();
        for _ in 0..4 {
            match dedup.acquire("abc") {
                FlightRole::Follower(w) => {
                    followers.fetch_add(1, Ordering::SeqCst);
                    waiters.push(w);
                }
                FlightRole::Leader(_) => panic!("expected follower"),
            }
        }
        assert_eq!(dedup.active_count(), 1);

        // Drop leader BEFORE followers start awaiting — watch channel must prevent lost wakeups.
        drop(guard);

        for mut w in waiters {
            tokio::time::timeout(Duration::from_secs(2), w.wait())
                .await
                .expect("follower must complete immediately");
        }
        assert_eq!(leaders.load(Ordering::SeqCst), 1);
        assert_eq!(followers.load(Ordering::SeqCst), 4);
        assert_eq!(dedup.active_count(), 0);
    }
}
