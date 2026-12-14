//! CPU-side sub-allocation over a fixed byte range, modeled on VMA's `VirtualBlock`
//! strategies (spec F2-12): [`BlockAllocator`] (best/first fit with coalescing) for
//! long-lived allocations inside one big `wgpu::Buffer`, and [`LinearAllocator`]
//! (bump + reset) for per-frame transient data. Pure bookkeeping — no GPU objects;
//! the caller owns the backing buffer and uploads into the returned offsets.

use std::collections::BTreeMap;

/// Placement strategy for [`BlockAllocator::alloc`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocStrategy {
    /// Smallest free block that fits (minimizes leftover).
    BestFit,
    /// Lowest-offset free block that fits.
    FirstFit,
}

/// Occupancy summary of a [`BlockAllocator`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocStats {
    /// Total managed bytes.
    pub total: u64,
    /// Bytes currently allocated.
    pub used: u64,
    /// Bytes currently free.
    pub free_bytes: u64,
    /// Largest single free block (0 when none).
    pub largest_free: u64,
    /// Number of free blocks.
    pub free_blocks: usize,
    /// Number of allocated blocks.
    pub used_blocks: usize,
}

#[derive(Clone, Copy, Debug)]
struct Block {
    size: u64,
    free: bool,
}

/// Sub-allocates one contiguous byte range with free-list placement and coalescing.
/// Offsets are stable until freed; freed neighbors merge back into single blocks.
#[derive(Clone, Debug)]
pub struct BlockAllocator {
    total: u64,
    blocks: BTreeMap<u64, Block>,
}

fn align_up(value: u64, align: u64) -> u64 {
    let align = align.max(1);
    value.div_ceil(align) * align
}

impl BlockAllocator {
    /// Manages `[0, total)` as one free block (empty when `total == 0`).
    pub fn new(total: u64) -> Self {
        let mut blocks = BTreeMap::new();
        if total > 0 {
            blocks.insert(
                0,
                Block {
                    size: total,
                    free: true,
                },
            );
        }
        Self { total, blocks }
    }

    /// Total managed bytes.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Allocates `size` bytes at an `align`-aligned offset. Returns `None` when no
    /// block fits (or `size == 0`).
    pub fn alloc(&mut self, size: u64, align: u64, strategy: AllocStrategy) -> Option<u64> {
        if size == 0 {
            return None;
        }
        let mut best: Option<(u64, u64, u64)> = None; // (block offset, aligned, leftover)
        for (&offset, block) in &self.blocks {
            if !block.free {
                continue;
            }
            let aligned = align_up(offset, align);
            let Some(end) = aligned.checked_add(size) else {
                continue;
            };
            let block_end = offset + block.size;
            if end > block_end {
                continue;
            }
            match strategy {
                AllocStrategy::FirstFit => {
                    best = Some((offset, aligned, block_end - end));
                    break;
                }
                AllocStrategy::BestFit => {
                    let leftover = block_end - end;
                    if best.is_none_or(|(_, _, current)| leftover < current) {
                        best = Some((offset, aligned, leftover));
                    }
                }
            }
        }
        let (offset, aligned, _) = best?;
        let original_size = self.blocks[&offset].size;
        self.blocks.remove(&offset);
        if aligned > offset {
            self.blocks.insert(
                offset,
                Block {
                    size: aligned - offset,
                    free: true,
                },
            );
        }
        let tail = original_size - (aligned - offset) - size;
        self.blocks.insert(aligned, Block { size, free: false });
        if tail > 0 {
            self.blocks.insert(
                aligned + size,
                Block {
                    size: tail,
                    free: true,
                },
            );
        }
        Some(aligned)
    }

    /// Frees the allocation starting exactly at `offset`, coalescing with free
    /// neighbors. Returns `false` when no live allocation starts there.
    pub fn free(&mut self, offset: u64) -> bool {
        let Some(block) = self.blocks.get_mut(&offset) else {
            return false;
        };
        if block.free {
            return false;
        }
        block.free = true;
        // Coalesce with the following block.
        let size = self.blocks[&offset].size;
        if let Some(next) = self.blocks.get(&(offset + size)) {
            if next.free {
                let next_size = next.size;
                self.blocks.remove(&(offset + size));
                self.blocks.get_mut(&offset).expect("just freed").size += next_size;
            }
        }
        // Coalesce with the preceding block.
        let prev_offset = self
            .blocks
            .range(..offset)
            .next_back()
            .map(|(&prev, _)| prev);
        if let Some(prev) = prev_offset {
            let prev_free = self.blocks[&prev].free;
            if prev_free {
                let size = self.blocks[&offset].size;
                self.blocks.remove(&offset);
                self.blocks.get_mut(&prev).expect("prev exists").size += size;
            }
        }
        true
    }

    /// Releases every allocation back to one free block.
    pub fn reset(&mut self) {
        self.blocks.clear();
        if self.total > 0 {
            self.blocks.insert(
                0,
                Block {
                    size: self.total,
                    free: true,
                },
            );
        }
    }

    /// Occupancy summary (used/free bytes, largest free block, block counts).
    pub fn stats(&self) -> AllocStats {
        let mut stats = AllocStats {
            total: self.total,
            used: 0,
            free_bytes: 0,
            largest_free: 0,
            free_blocks: 0,
            used_blocks: 0,
        };
        for block in self.blocks.values() {
            if block.free {
                stats.free_bytes += block.size;
                stats.largest_free = stats.largest_free.max(block.size);
                stats.free_blocks += 1;
            } else {
                stats.used += block.size;
                stats.used_blocks += 1;
            }
        }
        stats
    }
}

/// Bump allocator for per-frame transient data: allocations only move forward,
/// [`LinearAllocator::reset`] reclaims everything at the frame boundary (the
/// caller must guarantee the previous frame's GPU work is done — the usual
/// staging-ring fence discipline applies).
#[derive(Clone, Debug)]
pub struct LinearAllocator {
    total: u64,
    offset: u64,
}

impl LinearAllocator {
    /// Manages `[0, total)` as an empty bump range.
    pub fn new(total: u64) -> Self {
        Self { total, offset: 0 }
    }

    /// Allocates `size` bytes at an `align`-aligned offset; `None` when full.
    pub fn alloc(&mut self, size: u64, align: u64) -> Option<u64> {
        if size == 0 {
            return None;
        }
        let aligned = align_up(self.offset, align);
        let end = aligned.checked_add(size)?;
        if end > self.total {
            return None;
        }
        self.offset = end;
        Some(aligned)
    }

    /// Rewinds to offset 0 (all allocations considered dead).
    pub fn reset(&mut self) {
        self.offset = 0;
    }

    /// Bytes handed out so far.
    pub fn used(&self) -> u64 {
        self.offset
    }

    /// Bytes left before the bump pointer hits the end (ignoring future alignment padding).
    pub fn remaining(&self) -> u64 {
        self.total - self.offset
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_fit_picks_the_smallest_fitting_block() {
        let mut a = BlockAllocator::new(100);
        assert_eq!(a.alloc(40, 1, AllocStrategy::FirstFit), Some(0));
        assert_eq!(a.alloc(30, 1, AllocStrategy::FirstFit), Some(40));
        assert_eq!(a.alloc(30, 1, AllocStrategy::FirstFit), Some(70));
        assert!(a.free(0));
        assert!(a.free(70));
        // Free blocks: 40 @ 0, 30 @ 70. 25 fits both; best-fit takes the 30 block.
        assert_eq!(a.alloc(25, 1, AllocStrategy::BestFit), Some(70));
        // 35 fits only the 40 block.
        assert_eq!(a.alloc(35, 1, AllocStrategy::BestFit), Some(0));
    }

    #[test]
    fn first_fit_picks_the_lowest_fitting_offset() {
        let mut a = BlockAllocator::new(100);
        assert_eq!(a.alloc(40, 1, AllocStrategy::FirstFit), Some(0));
        assert_eq!(a.alloc(30, 1, AllocStrategy::FirstFit), Some(40));
        assert_eq!(a.alloc(30, 1, AllocStrategy::FirstFit), Some(70));
        assert!(a.free(0));
        assert!(a.free(70));
        assert_eq!(a.alloc(25, 1, AllocStrategy::FirstFit), Some(0));
    }

    #[test]
    fn alignment_pads_and_splits() {
        let mut a = BlockAllocator::new(64);
        assert_eq!(a.alloc(1, 16, AllocStrategy::FirstFit), Some(0));
        assert_eq!(a.alloc(1, 16, AllocStrategy::FirstFit), Some(16));
        let stats = a.stats();
        assert_eq!(stats.used, 2);
        assert_eq!(stats.used_blocks, 2);
    }

    #[test]
    fn free_coalesces_neighbors() {
        let mut a = BlockAllocator::new(90);
        let x = a.alloc(30, 1, AllocStrategy::FirstFit).unwrap();
        let y = a.alloc(30, 1, AllocStrategy::FirstFit).unwrap();
        let z = a.alloc(30, 1, AllocStrategy::FirstFit).unwrap();
        assert!(a.free(y));
        assert!(a.free(x));
        assert!(a.free(z));
        let stats = a.stats();
        assert_eq!(stats.free_blocks, 1);
        assert_eq!(stats.largest_free, 90);
        assert_eq!(stats.used, 0);
        // Double free and unknown offsets are rejected.
        assert!(!a.free(x));
        assert!(!a.free(7));
    }

    #[test]
    fn out_of_memory_and_zero_size_fail() {
        let mut a = BlockAllocator::new(16);
        assert_eq!(a.alloc(17, 1, AllocStrategy::BestFit), None);
        assert_eq!(a.alloc(0, 1, AllocStrategy::BestFit), None);
        assert_eq!(a.alloc(16, 1, AllocStrategy::BestFit), Some(0));
        assert_eq!(a.alloc(1, 1, AllocStrategy::BestFit), None);
        a.reset();
        assert_eq!(a.stats().largest_free, 16);
        assert_eq!(a.alloc(16, 1, AllocStrategy::FirstFit), Some(0));
    }

    #[test]
    fn linear_bump_and_reset() {
        let mut a = LinearAllocator::new(32);
        assert_eq!(a.alloc(5, 1), Some(0));
        assert_eq!(a.alloc(5, 8), Some(8));
        assert_eq!(a.used(), 13);
        assert_eq!(a.remaining(), 19);
        assert_eq!(a.alloc(20, 1), None);
        a.reset();
        assert_eq!(a.used(), 0);
        assert_eq!(a.alloc(32, 1), Some(0));
        assert_eq!(a.alloc(1, 1), None);
    }
}
