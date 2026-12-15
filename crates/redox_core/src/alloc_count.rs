//! Counting global allocator (F12-06): per-frame allocation accounting for
//! the profiler. Behind the `alloc-count` feature; without it the API
//! compiles but reports zeros ([`is_enabled`] is `false`).
//!
//! The allocator delegates to `System` and adds four atomic counters
//! (allocations, deallocations, bytes in/out). Attribution is process-wide
//! (all threads), like the editor's CPU timeline — per-system attribution
//! would need thread-local scopes and is out of scope; per-path proof comes
//! from the criterion benches and the steady-state test below.
//!
//! Mutually exclusive with any other `#[global_allocator]` in a binary
//! (e.g. the bench-only `mimalloc-global` statics): enabling both in one
//! binary is a compile error by construction.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static DEALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
static BYTES_IN: AtomicU64 = AtomicU64::new(0);
static BYTES_OUT: AtomicU64 = AtomicU64::new(0);

/// Cumulative allocation counters (monotonic since process start).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocSnapshot {
    /// Successful allocations.
    pub allocs: u64,
    /// Deallocations.
    pub deallocs: u64,
    /// Bytes allocated.
    pub bytes_in: u64,
    /// Bytes freed.
    pub bytes_out: u64,
}

impl AllocSnapshot {
    const ZERO: Self = Self {
        allocs: 0,
        deallocs: 0,
        bytes_in: 0,
        bytes_out: 0,
    };

    /// Live bytes at this snapshot (`bytes_in - bytes_out`).
    pub fn live_bytes(&self) -> i64 {
        self.bytes_in as i64 - self.bytes_out as i64
    }
}

/// Per-interval allocation delta (see [`take_frame_report`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AllocFrameReport {
    /// Allocations in the interval.
    pub allocs: u64,
    /// Deallocations in the interval.
    pub deallocs: u64,
    /// Bytes allocated in the interval.
    pub bytes_in: u64,
    /// Bytes freed in the interval.
    pub bytes_out: u64,
    /// Live bytes at the end of the interval.
    pub live_bytes: i64,
}

/// Whether the counting allocator is the process global allocator
/// (`alloc-count` feature compiled into `redox_core` for this binary).
pub fn is_enabled() -> bool {
    cfg!(feature = "alloc-count")
}

/// Current cumulative counters.
pub fn snapshot() -> AllocSnapshot {
    AllocSnapshot {
        allocs: ALLOC_COUNT.load(Ordering::Relaxed),
        deallocs: DEALLOC_COUNT.load(Ordering::Relaxed),
        bytes_in: BYTES_IN.load(Ordering::Relaxed),
        bytes_out: BYTES_OUT.load(Ordering::Relaxed),
    }
}

static LAST_REPORT: Mutex<AllocSnapshot> = Mutex::new(AllocSnapshot::ZERO);

/// Counters delta since the previous call (first call: since process
/// start). The editor profiler calls this once per redraw for its
/// per-frame allocation line; any other caller gets its own interval by
/// calling less often (single-consumer semantics by design).
pub fn take_frame_report() -> AllocFrameReport {
    let now = snapshot();
    let mut last = LAST_REPORT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let report = AllocFrameReport {
        allocs: now.allocs - last.allocs,
        deallocs: now.deallocs - last.deallocs,
        bytes_in: now.bytes_in - last.bytes_in,
        bytes_out: now.bytes_out - last.bytes_out,
        live_bytes: now.live_bytes(),
    };
    *last = now;
    report
}

/// The counting allocator itself (installed only with the feature).
pub struct CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: forwards the caller's layout contract to System verbatim.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
            BYTES_IN.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        DEALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        BYTES_OUT.fetch_add(layout.size() as u64, Ordering::Relaxed);
        // SAFETY: forwards the caller's layout contract to System verbatim.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[cfg(feature = "alloc-count")]
#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_are_all_zero_without_the_feature() {
        if !is_enabled() {
            assert_eq!(snapshot(), AllocSnapshot::ZERO);
        }
    }

    /// Steady-state proof (F12-06 acceptance): after warm-up frames, a
    /// dispatcher run over no-op systems allocates nothing.
    #[cfg(feature = "alloc-count")]
    #[test]
    fn warm_dispatcher_run_allocates_nothing() {
        use crate::dispatcher::{Dispatcher, Stage};
        let mut dispatcher: Dispatcher<()> = Dispatcher::new();
        for _ in 0..10 {
            dispatcher.add_system(Stage::Update, |_, _| {});
        }
        let mut world = redox_ecs::World::new();
        let mut ctx = ();
        for _ in 0..3 {
            dispatcher.run(&mut world, &mut ctx); // warm-up: caches/scratch
        }
        let before = snapshot();
        dispatcher.run(&mut world, &mut ctx);
        let after = snapshot();
        assert_eq!(
            after.allocs - before.allocs,
            0,
            "warm sequential-only dispatcher run must not allocate ({} allocs, {} bytes)",
            after.allocs - before.allocs,
            after.bytes_in - before.bytes_in
        );
    }
}
