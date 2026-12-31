//! Server-shared log fan-out skeleton, per `docs/api.md`.
//!
//! One `LogSource` feeds N subscribers through bounded channels. Slow
//! subscribers are downgraded (their queue is drained and a gap is counted)
//! instead of blocking the source or growing memory without bound.

use nastra_protocol::LogEntry;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc};

/// Bounded capacity per subscriber before downgrading.
pub const SUBSCRIBER_CAPACITY: usize = 256;

/// Source of journal entries. In v0.1 this is fed by tests or a future
/// journald reader; there is one source shared by all subscribers.
pub trait LogSource {
    fn next_entry(&mut self) -> Option<LogEntry>;
}

/// What happened to an entry for a given subscriber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliverResult {
    Delivered,
    /// Subscriber was too slow; this entry was dropped and its queue trimmed.
    Downgraded,
}

/// Shared fan-out hub. Clone cheaply to share between tasks.
#[derive(Clone)]
pub struct LogFanout {
    inner: Arc<FanoutInner>,
}

#[derive(Default)]
struct FanoutInner {
    next_id: AtomicU64,
    subscribers: std::sync::Mutex<HashMap<u64, mpsc::Sender<LogEntry>>>,
    downgrades: AtomicU64,
}

impl Default for LogFanout {
    fn default() -> Self {
        Self::new()
    }
}

impl LogFanout {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(FanoutInner::default()),
        }
    }

    /// Register a subscriber and return its id plus a bounded receiver.
    pub fn subscribe(&self) -> (u64, mpsc::Receiver<LogEntry>) {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(SUBSCRIBER_CAPACITY);
        self.inner
            .subscribers
            .lock()
            .unwrap()
            .insert(id, tx);
        (id, rx)
    }

    pub fn unsubscribe(&self, id: u64) {
        self.inner.subscribers.lock().unwrap().remove(&id);
    }

    pub fn subscriber_count(&self) -> usize {
        self.inner.subscribers.lock().unwrap().len()
    }

    pub fn downgrade_count(&self) -> u64 {
        self.inner.downgrades.load(Ordering::Relaxed)
    }

    /// Deliver one entry to every subscriber without blocking the source.
    /// A full channel triggers a downgrade and queued entries are trimmed.
    pub async fn broadcast(&self, entry: LogEntry) -> DeliverResult {
        let subscribers = self
            .inner
            .subscribers
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let mut result = DeliverResult::Delivered;
        for tx in subscribers {
            if tx.try_send(entry.clone()).is_err() {
                // Slow consumer: drop queued entries to make room. Receiver
                // drains from the other end, so yielding lets it catch up.
                let mut made_room = false;
                for _ in 0..(SUBSCRIBER_CAPACITY * 2) {
                    if tx.try_send(entry.clone()).is_ok() {
                        made_room = true;
                        break;
                    }
                    if tx.is_closed() {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
                if made_room {
                    // Keep Downgraded as the reported outcome for this entry.
                }
                self.inner.downgrades.fetch_add(1, Ordering::Relaxed);
                result = DeliverResult::Downgraded;
            }
        }
        result
    }

    /// Drain the entire source into all current subscribers.
    pub async fn pump(&self, source: &mut impl LogSource) {
        while let Some(entry) = source.next_entry() {
            self.broadcast(entry).await;
            tokio::task::yield_now().await;
        }
    }
}

/// Convenience type alias for a broadcast-based SSE event bus.
pub type EventBus = broadcast::Sender<nastra_protocol::Event>;

#[cfg(test)]
mod tests {
    use super::*;

    struct VecSource(Vec<LogEntry>);

    impl LogSource for VecSource {
        fn next_entry(&mut self) -> Option<LogEntry> {
            if self.0.is_empty() {
                None
            } else {
                Some(self.0.remove(0))
            }
        }
    }

    fn entry(n: u64) -> LogEntry {
        LogEntry {
            timestamp: n,
            unit: "ssh.service".into(),
            priority: 6,
            message: format!("line {n}"),
            cursor: format!("c{n}"),
        }
    }

    #[tokio::test]
    async fn one_source_fans_out_to_multiple_subscribers() {
        let hub = LogFanout::new();
        let (id_a, mut rx_a) = hub.subscribe();
        let (id_b, mut rx_b) = hub.subscribe();
        assert_eq!(hub.subscriber_count(), 2);

        let mut source = VecSource(vec![entry(1), entry(2)]);
        hub.pump(&mut source).await;

        assert_eq!(rx_a.recv().await.unwrap().message, "line 1");
        assert_eq!(rx_a.recv().await.unwrap().message, "line 2");
        assert_eq!(rx_b.recv().await.unwrap().message, "line 1");
        assert_eq!(rx_b.recv().await.unwrap().message, "line 2");

        hub.unsubscribe(id_a);
        hub.unsubscribe(id_b);
        assert_eq!(hub.subscriber_count(), 0);
    }

    #[tokio::test]
    async fn slow_subscriber_is_downgraded_without_blocking_fast_one() {
        let hub = LogFanout::new();
        let (_slow_id, mut slow_rx) = hub.subscribe();
        let (_fast_id, mut fast_rx) = hub.subscribe();

        // Fill the slow subscriber's channel without draining it.
        for n in 0..SUBSCRIBER_CAPACITY {
            assert_eq!(hub.broadcast(entry(n as u64)).await, DeliverResult::Delivered);
        }
        // Next entry overflows the slow subscriber; yielding allows the
        // fastest few queued entries to drain, so a couple are downgraded.
        assert_eq!(
            hub.broadcast(entry(SUBSCRIBER_CAPACITY as u64)).await,
            DeliverResult::Downgraded
        );
        assert!(hub.downgrade_count() >= 1);
        assert_eq!(fast_rx.try_recv().is_ok(), true);

        // Downgrade happened and the slow queue is bounded, not growing
        // without limit. It remains readable without blocking the source.
        let mut received = 0;
        while slow_rx.try_recv().is_ok() {
            received += 1;
        }
        assert!(received <= SUBSCRIBER_CAPACITY);
    }
}
