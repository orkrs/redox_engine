//! Bounded drop-oldest queue between log callers and the writer thread.
//!
//! `push` never blocks beyond the brief mutex: when the queue is full the
//! oldest entry is evicted and counted. This is the loss policy a game wants
//! — logging must never stall a frame, and the crash ring (written
//! synchronously by the caller) still holds what the file queue dropped.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};

/// One log record, formatted message plus capture-time metadata. The caller
/// formats `message` (the `log` crate's `Arguments` cannot cross threads);
/// decoration (timestamp rendering) happens on the writer thread.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Milliseconds since the Unix epoch, captured at the call site.
    pub ts_ms: u64,
    /// Record level.
    pub level: log::Level,
    /// Record target.
    pub target: String,
    /// Formatted message.
    pub message: String,
}

struct State {
    entries: VecDeque<Entry>,
    closed: bool,
}

/// FIFO queue with a hard capacity and drop-oldest eviction.
pub struct DropOldestQueue {
    state: Mutex<State>,
    available: Condvar,
    capacity: usize,
    dropped: AtomicU64,
}

impl DropOldestQueue {
    /// A queue holding at most `capacity` entries.
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(State {
                entries: VecDeque::with_capacity(capacity.min(1024)),
                closed: false,
            }),
            available: Condvar::new(),
            capacity: capacity.max(1),
            dropped: AtomicU64::new(0),
        }
    }

    /// Enqueues `entry`, evicting the oldest entry when full. After
    /// [`close`](Self::close) entries are counted as dropped and discarded.
    pub fn push(&self, entry: Entry) {
        let mut state = self.lock();
        if state.closed {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if state.entries.len() >= self.capacity {
            state.entries.pop_front();
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        state.entries.push_back(entry);
        self.available.notify_one();
    }

    /// Moves up to `max` entries into `out`, waiting while the queue is empty
    /// and open. Returns `false` only when closed and fully drained.
    pub fn pop_batch(&self, out: &mut Vec<Entry>, max: usize) -> bool {
        let mut state = self.lock();
        while state.entries.is_empty() && !state.closed {
            state = self
                .available
                .wait(state)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        let take = max.min(state.entries.len());
        out.extend(state.entries.drain(..take));
        take > 0 || !state.closed
    }

    /// Marks the queue closed; further pushes are dropped, waiting pops wake.
    pub fn close(&self) {
        self.lock().closed = true;
        self.available.notify_all();
    }

    /// Entries evicted (or refused after close) so far.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Entries currently queued.
    pub fn depth(&self) -> usize {
        self.lock().entries.len()
    }

    /// The capacity this queue was created with.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        // Logging must never panic a caller: recover from poisoning.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(message: &str) -> Entry {
        Entry {
            ts_ms: 0,
            level: log::Level::Info,
            target: "test".into(),
            message: message.into(),
        }
    }

    #[test]
    fn drop_oldest_keeps_the_newest_in_order() {
        let queue = DropOldestQueue::new(4);
        for i in 0..7 {
            queue.push(entry(&i.to_string()));
        }
        assert_eq!(queue.dropped(), 3);
        let mut out = Vec::new();
        assert!(queue.pop_batch(&mut out, 16));
        let messages: Vec<&str> = out.iter().map(|e| e.message.as_str()).collect();
        assert_eq!(messages, ["3", "4", "5", "6"]);
    }

    #[test]
    fn close_wakes_and_rejects() {
        let queue = DropOldestQueue::new(2);
        queue.push(entry("a"));
        queue.close();
        queue.push(entry("b"));
        assert_eq!(queue.dropped(), 1);
        let mut out = Vec::new();
        assert!(
            queue.pop_batch(&mut out, 16),
            "entry before close still drains"
        );
        assert_eq!(out.len(), 1);
        assert!(!queue.pop_batch(&mut out, 16), "closed and drained");
    }
}
