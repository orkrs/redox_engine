//! Memory-mapped crash-tail ring: the last 1024 log lines, written
//! synchronously by the logging caller so they survive a crash even when the
//! file-writer queue behind them did not drain.
//!
//! Layout (native endianness — same-machine, same-run only, never portable):
//! 64-byte header, then 1024 slots of 4096 bytes. Slot: `seq u64 @0`,
//! `len u32 @8`, payload from byte 12 (4084 usable, truncation marker kept
//! inside). Writers publish with a seqlock: store seq=0, fence, copy payload,
//! store seq — readers validate seq before/after copying and drop torn slots.
//!
//! This module is the crate's single `unsafe` pocket (atomic access to mapped
//! bytes); everything else is safe code over it.

#![allow(unsafe_code)]

use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

/// Header magic (`RDOXLG01`).
pub const MAGIC: u64 = u64::from_le_bytes(*b"RDOXLG01");
const VERSION: u32 = 1;
/// Header size in bytes.
pub const HEADER_SIZE: usize = 64;
/// Slots in the ring.
pub const SLOT_COUNT: usize = 1024;
/// Bytes per slot.
pub const SLOT_SIZE: usize = 4096;
/// Total mapped size: header + slots.
pub const TOTAL_SIZE: usize = HEADER_SIZE + SLOT_COUNT * SLOT_SIZE;
const PAYLOAD_OFFSET: usize = 12;
const MAX_PAYLOAD: usize = SLOT_SIZE - PAYLOAD_OFFSET;
const TRUNC_MARKER: &str = " [truncated]";

/// Why a ring snapshot failed; the caller keeps the ring file for a retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    /// The file is not a well-formed ring (bad size/header).
    Corrupt,
    /// An IO error prevented reading.
    Io,
}

/// The mapped ring file.
pub struct Ring {
    map: memmap2::MmapMut,
    base: usize,
}

impl Ring {
    /// Creates (or truncates) the ring at `path`, writes the header for `pid`.
    pub fn create(path: &Path, pid: u32) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)?;
        file.set_len(TOTAL_SIZE as u64)?;
        // SAFETY: the file was just sized to TOTAL_SIZE; the mapping covers it.
        let mut map = unsafe { memmap2::MmapMut::map_mut(&file) }?;
        write_u64(&mut map[0..8], MAGIC);
        write_u32(&mut map[8..12], VERSION);
        write_u32(&mut map[12..16], SLOT_COUNT as u32);
        write_u32(&mut map[16..20], SLOT_SIZE as u32);
        write_u32(&mut map[20..24], pid);
        map.flush()?;
        Ok(Self {
            base: map.as_ptr() as usize,
            map,
        })
    }

    /// Publishes `payload` as sequence `seq` (caller-allocated, monotonic
    /// from 1). Safe to call concurrently; a slot reused within 1024
    /// sequences tears at most one line, which the reader drops.
    pub fn write_line(&self, seq: u64, payload: &str) {
        let slot = ((seq - 1) % SLOT_COUNT as u64) as usize;
        let slot_ptr = self.base + HEADER_SIZE + slot * SLOT_SIZE;
        // SAFETY: slot_ptr is SLOT_SIZE-aligned inside the mapping (header is
        // 64 B, slots are 4096 B), so seq/len accesses are properly aligned.
        let seq_slot = unsafe { AtomicU64::from_ptr(slot_ptr as *mut u64) };
        let len_slot = unsafe { AtomicU32::from_ptr((slot_ptr + 8) as *mut u32) };
        seq_slot.store(0, Ordering::Release);
        fence(Ordering::SeqCst);
        let truncated: String;
        let (text, len) = if payload.len() > MAX_PAYLOAD {
            let cut = floor_char_boundary(payload, MAX_PAYLOAD - TRUNC_MARKER.len());
            truncated = format!("{}{TRUNC_MARKER}", &payload[..cut]);
            (truncated.as_bytes(), truncated.len())
        } else {
            (payload.as_bytes(), payload.len())
        };
        // SAFETY: payload+len stay inside this slot by construction above.
        unsafe {
            std::ptr::copy_nonoverlapping(
                text.as_ptr(),
                (slot_ptr + PAYLOAD_OFFSET) as *mut u8,
                len,
            );
        }
        len_slot.store(len as u32, Ordering::Relaxed);
        fence(Ordering::SeqCst);
        seq_slot.store(seq, Ordering::Release);
    }

    /// Marks the ring finished (magic cleared) so a later sweep treats any
    /// leftover as not-a-ring. Called on clean exit only.
    pub fn invalidate(&self) {
        // SAFETY: offset 0 is the aligned header magic inside the mapping.
        let magic = unsafe { AtomicU64::from_ptr(self.base as *mut u64) };
        magic.store(0, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }

    /// Flushes the mapping to the file.
    pub fn flush(&self) -> io::Result<()> {
        self.map.flush()
    }
}

/// Reads a ring file back: valid slot payloads sorted by sequence. A torn or
/// invalid slot is skipped; a malformed file is `Err(Corrupt)` (keep the
/// file). An empty-but-valid ring returns an empty vec.
pub fn snapshot(path: &Path) -> Result<Vec<String>, SnapshotError> {
    let file = std::fs::File::open(path).map_err(|_| SnapshotError::Io)?;
    let len = file.metadata().map_err(|_| SnapshotError::Io)?.len();
    if len != TOTAL_SIZE as u64 {
        return Err(SnapshotError::Corrupt);
    }
    // SAFETY: the file is exactly TOTAL_SIZE; we only read from the mapping.
    let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|_| SnapshotError::Io)?;
    if read_u64(&map[0..8]) != MAGIC
        || read_u32(&map[8..12]) != VERSION
        || read_u32(&map[12..16]) != SLOT_COUNT as u32
        || read_u32(&map[16..20]) != SLOT_SIZE as u32
    {
        return Err(SnapshotError::Corrupt);
    }
    let mut found: Vec<(u64, String)> = Vec::new();
    for slot in 0..SLOT_COUNT {
        let slot_base = HEADER_SIZE + slot * SLOT_SIZE;
        // SAFETY: slot_base is aligned and inside the mapping (checked size).
        let seq_slot =
            unsafe { AtomicU64::from_ptr((map.as_ptr() as usize + slot_base) as *mut u64) };
        let seq = seq_slot.load(Ordering::Acquire);
        if seq == 0 {
            continue;
        }
        fence(Ordering::Acquire);
        let len = read_u32(&map[slot_base + 8..slot_base + 12]) as usize;
        if len == 0 || len > MAX_PAYLOAD {
            continue;
        }
        let start = slot_base + PAYLOAD_OFFSET;
        let text = String::from_utf8_lossy(&map[start..start + len]).into_owned();
        fence(Ordering::Acquire);
        if seq_slot.load(Ordering::Acquire) != seq {
            continue; // torn while reading
        }
        found.push((seq, text));
    }
    found.sort_by_key(|(seq, _)| *seq);
    Ok(found.into_iter().map(|(_, text)| text).collect())
}

fn write_u32(dst: &mut [u8], value: u32) {
    dst.copy_from_slice(&value.to_le_bytes());
}

fn write_u64(dst: &mut [u8], value: u64) {
    dst.copy_from_slice(&value.to_le_bytes());
}

fn read_u32(src: &[u8]) -> u32 {
    u32::from_le_bytes(src.try_into().expect("4-byte slice"))
}

fn read_u64(src: &[u8]) -> u64 {
    u64::from_le_bytes(src.try_into().expect("8-byte slice"))
}

fn floor_char_boundary(text: &str, max_bytes: usize) -> usize {
    let mut cut = max_bytes.min(text.len());
    while cut > 0 && !text.is_char_boundary(cut) {
        cut -= 1;
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_ring(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("redox_ring_{tag}_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("test.log.ring")
    }

    #[test]
    fn written_lines_snapshot_back_in_order() {
        let path = temp_ring("order");
        let _ = std::fs::remove_file(&path);
        let ring = Ring::create(&path, 42).unwrap();
        ring.write_line(1, "first");
        ring.write_line(2, "second");
        ring.write_line(3, "third");
        drop(ring);
        assert_eq!(
            snapshot(&path).unwrap(),
            ["first", "second", "third"],
            "oldest to newest by sequence"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wrap_keeps_the_newest_window() {
        let path = temp_ring("wrap");
        let _ = std::fs::remove_file(&path);
        let ring = Ring::create(&path, 42).unwrap();
        for seq in 1..=(SLOT_COUNT as u64 + 5) {
            ring.write_line(seq, &format!("line-{seq}"));
        }
        drop(ring);
        let lines = snapshot(&path).unwrap();
        assert_eq!(lines.len(), SLOT_COUNT);
        assert_eq!(lines[0], format!("line-{}", 6));
        assert_eq!(lines[SLOT_COUNT - 1], format!("line-{}", SLOT_COUNT + 5));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn long_lines_truncate_at_a_char_boundary_with_marker() {
        let path = temp_ring("trunc");
        let _ = std::fs::remove_file(&path);
        let ring = Ring::create(&path, 42).unwrap();
        let long = "日本".repeat(2000); // 6000 bytes
        ring.write_line(1, &long);
        drop(ring);
        let lines = snapshot(&path).unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].len() <= MAX_PAYLOAD);
        assert!(lines[0].ends_with(TRUNC_MARKER), "{:.20}...", lines[0]);
        assert!(std::str::from_utf8(lines[0].as_bytes()).is_ok());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn corrupted_ring_is_rejected_not_guessed() {
        let path = temp_ring("corrupt");
        std::fs::write(&path, b"tiny").unwrap();
        assert_eq!(snapshot(&path), Err(SnapshotError::Corrupt));
        let _ = std::fs::remove_file(&path);
    }
}
