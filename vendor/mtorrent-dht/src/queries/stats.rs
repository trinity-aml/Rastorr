use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What a DHT node knows and does, for other threads.
#[derive(Debug, Default)]
pub struct Stats {
    pub(crate) id: OnceLock<[u8; 20]>,
    pub(crate) nodes: AtomicUsize,
    pub(crate) outstanding: AtomicUsize,
    pub(crate) announced: AtomicUsize,
    pub(crate) attempted: AtomicUsize,
}

impl Stats {
    /// The ID of the node, zeros before it is chosen
    pub fn id(&self) -> [u8; 20] {
        self.id.get().copied().unwrap_or_default()
    }

    /// Nodes in the routing table. All of them have answered recently.
    pub fn nodes(&self) -> usize {
        self.nodes.load(Ordering::Relaxed)
    }

    /// Queries that wait for an answer
    pub fn outstanding(&self) -> usize {
        self.outstanding.load(Ordering::Relaxed)
    }

    /// How many times another node has taken the address of a peer from this one
    pub fn announced(&self) -> usize {
        self.announced.load(Ordering::Relaxed)
    }

    /// All queries so far
    pub fn attempted(&self) -> usize {
        self.attempted.load(Ordering::Relaxed)
    }

    /// Counts a query, which is outstanding until the result is dropped.
    pub(super) fn count_query(&self) -> impl Drop {
        struct Outstanding<'a>(&'a AtomicUsize);
        impl Drop for Outstanding<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::Relaxed);
            }
        }
        self.attempted.fetch_add(1, Ordering::Relaxed);
        self.outstanding.fetch_add(1, Ordering::Relaxed);
        Outstanding(&self.outstanding)
    }
}
