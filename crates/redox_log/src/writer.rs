//! Background writer thread: drains the queue, decorates entries
//! (timestamp/level/target), encodes them into a reusable buffer and writes
//! to the run's `.log` file. On IO failure it drops the file, keeps draining
//! and counts discarded lines — logging never propagates errors to callers.

use std::fs::File;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use crate::names::iso_from_ms;
use crate::queue::{DropOldestQueue, Entry};

/// Counters the writer thread maintains (also read by `redox_log::stats`).
#[derive(Default)]
pub struct WriterStats {
    /// Lines written to the file.
    pub lines_written: AtomicU64,
    /// Bytes written to the file.
    pub bytes_written: AtomicU64,
    /// Lines discarded after the file became unwritable.
    pub lines_discarded: AtomicU64,
    /// Whether writing has failed (file dropped).
    pub failed: AtomicBool,
}

/// The decorated file line for one entry (without trailing newline).
pub fn file_line(entry: &Entry) -> String {
    format!(
        "{} {:<5} {}: {}",
        iso_from_ms(entry.ts_ms),
        entry.level,
        entry.target,
        entry.message
    )
}

/// Flush cadence while dirty.
const FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);
/// Max entries drained per wakeup (producers cannot starve flush reporting).
const BATCH: usize = 256;

/// Spawns the writer thread owning `file`. The thread ends when the queue is
/// closed and drained; join it for a final flush.
pub fn spawn(
    file: File,
    queue: Arc<DropOldestQueue>,
    stats: Arc<WriterStats>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("redox_log-writer".into())
        .spawn(move || run(file, queue, stats))
        .expect("writer thread spawn")
}

fn run(file: File, queue: Arc<DropOldestQueue>, stats: Arc<WriterStats>) {
    let mut file: Option<File> = Some(file);
    let mut buffer: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut batch: Vec<Entry> = Vec::with_capacity(BATCH);
    let mut last_flush = Instant::now();
    let mut last_dropped_reported = 0u64;
    // Lines buffered but not yet known to be persisted. Counted into
    // `lines_written` only after a successful `write_all`, and into
    // `lines_discarded` when the write (or the file) fails.
    let mut pending_lines: u64 = 0;
    loop {
        batch.clear();
        let more = queue.pop_batch(&mut batch, BATCH);
        let dropped_now = queue.dropped();
        let mut dirty = false;
        if dropped_now > last_dropped_reported && file.is_some() {
            buffer.extend_from_slice(
                format!(
                    "--- {} log line(s) dropped (queue full at {}/{}) ---\n",
                    dropped_now - last_dropped_reported,
                    queue.depth(),
                    queue.capacity()
                )
                .as_bytes(),
            );
            pending_lines += 1;
            dirty = true;
        }
        last_dropped_reported = dropped_now;
        for entry in &batch {
            if file.is_none() {
                stats.lines_discarded.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            buffer.extend_from_slice(file_line(entry).as_bytes());
            buffer.push(b'\n');
            pending_lines += 1;
            dirty = true;
        }
        let mut failed_now = false;
        if let Some(f) = file.as_mut() {
            if !buffer.is_empty() {
                match f.write_all(&buffer) {
                    Ok(()) => {
                        stats.lines_written.fetch_add(pending_lines, Ordering::Relaxed);
                        pending_lines = 0;
                        stats
                            .bytes_written
                            .fetch_add(buffer.len() as u64, Ordering::Relaxed);
                        buffer.clear();
                    }
                    Err(_) => failed_now = true,
                }
            }
            if !failed_now && dirty && last_flush.elapsed() >= FLUSH_INTERVAL {
                if f.flush().is_err() {
                    failed_now = true;
                } else {
                    last_flush = Instant::now();
                }
            }
        }
        if failed_now {
            if pending_lines > 0 {
                stats.lines_discarded.fetch_add(pending_lines, Ordering::Relaxed);
                pending_lines = 0;
            }
            fail(&mut file, &stats);
        }
        if !more {
            break;
        }
    }
    if let Some(mut f) = file.take() {
        if !buffer.is_empty() {
            match f.write_all(&buffer) {
                Ok(()) => {
                    stats.lines_written.fetch_add(pending_lines, Ordering::Relaxed);
                    stats
                        .bytes_written
                        .fetch_add(buffer.len() as u64, Ordering::Relaxed);
                }
                Err(_) => {
                    stats.lines_discarded.fetch_add(pending_lines, Ordering::Relaxed);
                }
            }
        }
        let _ = f.flush();
    }
}

fn fail(file: &mut Option<File>, stats: &WriterStats) {
    *file = None;
    stats.failed.store(true, Ordering::Release);
    let _ = io::Error::last_os_error(); // surfaced via stats().writer_failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_lines_carry_timestamp_level_target() {
        let entry = Entry {
            ts_ms: 1_700_000_000_123,
            level: log::Level::Warn,
            target: "redox_core::dispatcher".into(),
            message: "slow system".into(),
        };
        assert_eq!(
            file_line(&entry),
            "2023-11-14T22:13:20.123Z WARN  redox_core::dispatcher: slow system"
        );
    }
}
