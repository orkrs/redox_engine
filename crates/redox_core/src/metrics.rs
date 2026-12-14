//! Small lock-friendly CPU-time statistics primitives.
//!
//! [`WindowStats`] keeps the most recent samples in a fixed-capacity ring
//! buffer. [`SystemMetrics`] combines one window with atomic counters so a
//! reader can either peek at possibly-torn values lock-free
//! ([`SystemMetrics::snapshot_atomic`]) or take a coherent snapshot under
//! the window lock ([`SystemMetrics::snapshot_consistent`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Default number of samples kept by a [`WindowStats`].
pub const DEFAULT_WINDOW: usize = 50;

/// Fixed-capacity ring buffer of `u64` samples (e.g. nanosecond timings).
///
/// Once the buffer is full, each [`push`](Self::push) evicts the oldest
/// sample. A capacity of `0` is clamped to `1` so the buffer always holds
/// at least the latest sample.
#[derive(Clone, Debug)]
pub struct WindowStats {
    buffer: Vec<u64>,
    next: usize,
    len: usize,
}

impl Default for WindowStats {
    fn default() -> Self {
        Self::new(DEFAULT_WINDOW)
    }
}

impl WindowStats {
    /// Creates an empty window holding at most `capacity` samples.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            buffer: vec![0; capacity],
            next: 0,
            len: 0,
        }
    }

    /// Maximum number of samples retained.
    pub fn capacity(&self) -> usize {
        self.buffer.len()
    }

    /// Appends a sample, evicting the oldest one when the window is full.
    pub fn push(&mut self, sample: u64) {
        self.buffer[self.next] = sample;
        self.next = (self.next + 1) % self.buffer.len();
        if self.len < self.buffer.len() {
            self.len += 1;
        }
    }

    /// Number of samples currently stored.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether no samples are stored.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Drops all stored samples (capacity is unchanged).
    pub fn clear(&mut self) {
        self.next = 0;
        self.len = 0;
    }

    fn samples(&self) -> &[u64] {
        &self.buffer[..self.len]
    }

    /// Arithmetic mean of the stored samples, or `0.0` when empty.
    pub fn mean(&self) -> f64 {
        if self.len == 0 {
            return 0.0;
        }
        let total: u128 = self.samples().iter().map(|&s| u128::from(s)).sum();
        total as f64 / self.len as f64
    }

    /// Smallest stored sample, or `0` when empty.
    pub fn min(&self) -> u64 {
        self.samples().iter().copied().min().unwrap_or(0)
    }

    /// Largest stored sample, or `0` when empty.
    pub fn max(&self) -> u64 {
        self.samples().iter().copied().max().unwrap_or(0)
    }

    /// Nearest-rank percentile of the stored samples.
    ///
    /// `p` is a percentage in `[0, 100]`; values in `(0, 1]` are read as a
    /// fraction instead (so `0.95` and `95.0` both mean the 95th
    /// percentile), and out-of-range values are clamped. The rank is
    /// `ceil(p / 100 * n)` clamped to `1..=n`, so `percentile(0)` returns
    /// the minimum and `percentile(100)` the maximum. Returns `0` when
    /// empty.
    pub fn percentile(&self, p: f32) -> u64 {
        if self.len == 0 {
            return 0;
        }
        let frac = if p > 0.0 && p <= 1.0 {
            p
        } else {
            (p / 100.0).clamp(0.0, 1.0)
        };
        let mut sorted = self.samples().to_vec();
        sorted.sort_unstable();
        let rank = (frac * self.len as f32).ceil() as usize;
        let rank = rank.clamp(1, self.len);
        sorted[rank - 1]
    }

    /// Median (50th percentile) of the stored samples.
    pub fn p50(&self) -> u64 {
        self.percentile(50.0)
    }

    /// 95th percentile of the stored samples.
    pub fn p95(&self) -> u64 {
        self.percentile(95.0)
    }
}

/// Point-in-time view of a [`SystemMetrics`].
#[derive(Clone, Debug, PartialEq)]
pub struct MetricsSnapshot {
    /// Largest sample ever recorded.
    pub peak_ns: u64,
    /// Sum of all recorded samples.
    pub total_ns: u64,
    /// Number of samples ever recorded.
    pub count: u64,
    /// Mean of the samples currently in the window.
    pub mean_ns: f64,
    /// 95th percentile of the samples currently in the window.
    pub p95_ns: u64,
}

/// Per-system CPU-time accumulator: a [`WindowStats`] behind a mutex plus
/// atomic `peak`/`total`/`count` counters.
///
/// [`record`](Self::record) takes the window lock first and updates the
/// atomics while still holding it. [`snapshot_consistent`](Self::snapshot_consistent)
/// acquires the same lock before reading the atomics, so no record can be
/// in flight and the snapshot is coherent.
pub struct SystemMetrics {
    /// Sample window; locked before touching the atomics (see type docs).
    pub window: Mutex<WindowStats>,
    /// Largest recorded sample; raised with `fetch_max`.
    pub peak: AtomicU64,
    /// Sum of all recorded samples.
    pub total: AtomicU64,
    /// Number of recorded samples.
    pub count: AtomicU64,
}

impl Default for SystemMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemMetrics {
    /// Creates empty metrics with a [`DEFAULT_WINDOW`]-sample window.
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_WINDOW)
    }

    /// Creates empty metrics keeping at most `capacity` window samples.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            window: Mutex::new(WindowStats::new(capacity)),
            peak: AtomicU64::new(0),
            total: AtomicU64::new(0),
            count: AtomicU64::new(0),
        }
    }

    fn lock_window(&self) -> std::sync::MutexGuard<'_, WindowStats> {
        self.window
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Records one sample: pushes it into the window and updates the
    /// atomic counters (`peak` via `fetch_max`, so a smaller sample never
    /// lowers the peak).
    pub fn record(&self, ns: u64) {
        let mut window = self.lock_window();
        window.push(ns);
        self.peak.fetch_max(ns, Ordering::Relaxed);
        self.total.fetch_add(ns, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    /// Reads the atomic counters without the window lock.
    ///
    /// The snapshot may be torn: the three counters can come from
    /// different points in time, and the window fields are read with
    /// `try_lock`, so they may lag behind (or read as zero while a
    /// [`record`](Self::record) holds the lock). Use
    /// [`snapshot_consistent`](Self::snapshot_consistent) when coherence
    /// matters more than never blocking.
    pub fn snapshot_atomic(&self) -> MetricsSnapshot {
        let (mean_ns, p95_ns) = match self.window.try_lock() {
            Ok(window) => (window.mean(), window.p95()),
            Err(_) => (0.0, 0),
        };
        MetricsSnapshot {
            peak_ns: self.peak.load(Ordering::Relaxed),
            total_ns: self.total.load(Ordering::Relaxed),
            count: self.count.load(Ordering::Relaxed),
            mean_ns,
            p95_ns,
        }
    }

    /// Reads atomics and window coherently: takes the window lock first,
    /// so no [`record`](Self::record) is in flight while the atomics are
    /// read and every field describes the same set of samples.
    pub fn snapshot_consistent(&self) -> MetricsSnapshot {
        let window = self.lock_window();
        MetricsSnapshot {
            peak_ns: self.peak.load(Ordering::Relaxed),
            total_ns: self.total.load(Ordering::Relaxed),
            count: self.count.load(Ordering::Relaxed),
            mean_ns: window.mean(),
            p95_ns: window.p95(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_evicts_oldest_at_capacity() {
        let mut window = WindowStats::new(3);
        for sample in [10, 20, 30, 40] {
            window.push(sample);
        }
        assert_eq!(window.len(), 3);
        assert_eq!(window.capacity(), 3);
        assert_eq!(window.min(), 20);
        assert_eq!(window.max(), 40);
        assert_eq!(window.mean(), 30.0);
    }

    #[test]
    fn empty_window_reads_zero() {
        let mut window = WindowStats::new(4);
        assert!(window.is_empty());
        assert_eq!(window.mean(), 0.0);
        assert_eq!(window.min(), 0);
        assert_eq!(window.max(), 0);
        assert_eq!(window.p50(), 0);
        assert_eq!(window.p95(), 0);
        assert_eq!(window.percentile(95.0), 0);

        window.push(7);
        assert!(!window.is_empty());
        window.clear();
        assert_eq!(window.len(), 0);
        assert!(window.is_empty());
        assert_eq!(window.mean(), 0.0);
    }

    #[test]
    fn percentile_edges_and_nearest_rank() {
        let mut window = WindowStats::new(100);
        for sample in 1..=100 {
            window.push(sample);
        }
        assert_eq!(window.percentile(0.0), 1);
        assert_eq!(window.percentile(100.0), 100);
        assert_eq!(window.percentile(150.0), 100);
        assert_eq!(window.p50(), 50);
        assert_eq!(window.p95(), 95);
        assert_eq!(window.percentile(0.95), 95);
        assert_eq!(window.percentile(0.5), 50);
    }

    #[test]
    fn percentile_after_eviction_uses_retained_samples() {
        let mut window = WindowStats::new(4);
        for sample in [100, 1, 2, 3, 4] {
            window.push(sample);
        }
        assert_eq!(window.max(), 4);
        assert_eq!(window.p50(), 2);
        assert_eq!(window.p95(), 4);
    }

    #[test]
    fn peak_is_monotonic_under_fetch_max() {
        let metrics = SystemMetrics::new();
        metrics.record(100);
        metrics.record(50);
        metrics.record(75);
        let snapshot = metrics.snapshot_consistent();
        assert_eq!(snapshot.peak_ns, 100);
        assert_eq!(snapshot.total_ns, 225);
        assert_eq!(snapshot.count, 3);
    }

    #[test]
    fn atomic_and_consistent_snapshots_agree_when_quiescent() {
        let metrics = SystemMetrics::with_capacity(3);
        for sample in [1, 2, 3, 4] {
            metrics.record(sample);
        }
        let atomic = metrics.snapshot_atomic();
        let consistent = metrics.snapshot_consistent();
        assert_eq!(atomic, consistent);
        assert_eq!(consistent.peak_ns, 4);
        assert_eq!(consistent.total_ns, 10);
        assert_eq!(consistent.count, 4);
        assert_eq!(consistent.mean_ns, 3.0);
        assert_eq!(consistent.p95_ns, 4);
    }

    #[test]
    fn counters_survive_concurrent_recording() {
        let metrics = std::sync::Arc::new(SystemMetrics::new());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let metrics = std::sync::Arc::clone(&metrics);
            handles.push(std::thread::spawn(move || {
                for ns in 0..250u64 {
                    metrics.record(ns);
                }
            }));
        }
        for handle in handles {
            handle.join().expect("recorder thread");
        }
        let snapshot = metrics.snapshot_consistent();
        assert_eq!(snapshot.count, 1000);
        assert_eq!(snapshot.peak_ns, 249);
        assert_eq!(snapshot.total_ns, 4 * (0..250u64).sum::<u64>());
        assert_eq!(metrics.snapshot_atomic(), snapshot);
    }
}
