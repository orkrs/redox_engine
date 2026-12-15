//! Scratch buffers for hot paths (F12-06): a stack-first span for short
//! temporary lists and a bounded pool of reusable `Vec`s.
//!
//! The rules this module encodes:
//! - Short temp lists (a handful of items) never touch the heap
//!   ([`ScratchSpan`] stores up to 8 elements inline).
//! - Owner-held buffers are reused across frames instead of reallocated
//!   ([`VecPool`]), so steady-state frames allocate nothing.
//! - A pool never hoards: returned buffers over the
//!   [`POOL_RETURN_CEILING_BYTES`] ceiling are dropped, so one spike frame
//!   cannot permanently inflate retained memory, and the free list itself
//!   is capped.

use smallvec::SmallVec;

/// Buffers whose capacity (in bytes) exceeds this are dropped on return to
/// a [`VecPool`] instead of retained.
pub const POOL_RETURN_CEILING_BYTES: usize = 4096;

/// Max Vecs kept in a pool's free list.
const POOL_FREE_CAP: usize = 8;

/// Stack-first temporary list: up to 8 elements live inline with no heap
/// allocation; beyond that it spills to a single heap buffer like a `Vec`.
#[derive(Clone, Debug, Default)]
pub struct ScratchSpan<T> {
    buf: SmallVec<[T; 8]>,
}

impl<T> ScratchSpan<T> {
    /// An empty span (inline storage, no allocation).
    pub fn new() -> Self {
        Self {
            buf: SmallVec::new(),
        }
    }

    /// Appends one element.
    pub fn push(&mut self, value: T) {
        self.buf.push(value);
    }

    /// Appends all elements from an iterator.
    pub fn extend(&mut self, values: impl IntoIterator<Item = T>) {
        self.buf.extend(values);
    }

    /// Removes all elements, retaining capacity.
    pub fn clear(&mut self) {
        self.buf.clear();
    }

    /// The elements as a slice.
    pub fn as_slice(&self) -> &[T] {
        &self.buf
    }

    /// Number of elements.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Whether the span is empty.
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Whether storage is still inline (no heap allocation has happened).
    pub fn is_inline(&self) -> bool {
        !self.buf.spilled()
    }
}

impl<T> std::ops::Deref for ScratchSpan<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.buf
    }
}

/// A tiny pool of cleared `Vec<T>` buffers. Owners keep one as a field and
/// `take`/`put` around the phase that needs the buffer; `put` enforces the
/// [`POOL_RETURN_CEILING_BYTES`] retention ceiling.
#[derive(Debug, Default)]
pub struct VecPool<T> {
    free: Vec<Vec<T>>,
}

impl<T> VecPool<T> {
    /// An empty pool.
    pub fn new() -> Self {
        Self { free: Vec::new() }
    }

    /// Takes a cleared buffer (reused when available, fresh otherwise).
    pub fn take(&mut self) -> Vec<T> {
        match self.free.pop() {
            Some(mut buf) => {
                buf.clear();
                buf
            }
            None => Vec::new(),
        }
    }

    /// Returns a buffer to the pool. Buffers over the byte ceiling, and
    /// buffers beyond the free-list cap, are dropped instead of retained.
    pub fn put(&mut self, buf: Vec<T>) {
        let bytes = buf.capacity() * std::mem::size_of::<T>();
        if bytes <= POOL_RETURN_CEILING_BYTES && self.free.len() < POOL_FREE_CAP {
            self.free.push(buf);
        }
    }

    /// How many buffers are currently pooled.
    pub fn pooled(&self) -> usize {
        self.free.len()
    }

    /// Total retained capacity across pooled buffers (in elements).
    pub fn retained_capacity(&self) -> usize {
        self.free.iter().map(Vec::capacity).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_span_stays_inline_for_short_lists() {
        let mut span = ScratchSpan::new();
        for i in 0..8 {
            span.push(i);
        }
        assert!(span.is_inline(), "8 elements fit the inline storage");
        assert_eq!(span.as_slice(), &[0, 1, 2, 3, 4, 5, 6, 7]);
        span.push(8);
        assert!(!span.is_inline(), "the 9th element spills to the heap");
        assert_eq!(span.len(), 9);
        span.clear();
        assert!(span.is_empty());
        assert!(!span.is_inline(), "capacity is retained after clear");
    }

    #[test]
    fn pool_reuses_small_buffers() {
        let mut pool: VecPool<u32> = VecPool::new();
        let mut buf = pool.take();
        buf.extend(0..100);
        let cap = buf.capacity();
        pool.put(buf);
        assert_eq!(pool.pooled(), 1);
        let again = pool.take();
        assert!(again.is_empty(), "taken buffers come back cleared");
        assert_eq!(again.capacity(), cap, "same allocation reused");
    }

    #[test]
    fn pool_drops_buffers_over_the_ceiling() {
        let mut pool: VecPool<u8> = VecPool::new();
        let big: Vec<u8> = vec![0u8; POOL_RETURN_CEILING_BYTES * 2];
        assert!(big.capacity() > POOL_RETURN_CEILING_BYTES);
        pool.put(big);
        assert_eq!(pool.pooled(), 0, "oversized buffers are not retained");
        let fresh: Vec<u8> = pool.take();
        assert_eq!(fresh.capacity(), 0);
    }

    #[test]
    fn pool_free_list_is_bounded() {
        let mut pool: VecPool<u64> = VecPool::new();
        for _ in 0..POOL_FREE_CAP + 4 {
            pool.put(vec![1u64; 4]);
        }
        assert_eq!(pool.pooled(), POOL_FREE_CAP);
    }
}
