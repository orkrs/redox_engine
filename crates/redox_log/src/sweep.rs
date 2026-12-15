//! Startup sweep: find rings of dead runs in the log directory, snapshot
//! them into `<stem>.previous-crash.log`, delete the ring, and prune old
//! recovered tails. Liveness is an exclusive-lock probe on the ring file
//! (the owner holds the lock for its whole run), never pid guessing — pid
//! reuse and Windows make pid checks unreliable.
//!
//! The sweep is best-effort: any failure keeps the ring for the next run and
//! never blocks startup.

use std::fs::OpenOptions;
use std::path::Path;

use fs2::FileExt;

use crate::names::{crash_file_name, parse_crash_stem, parse_ring_stem};
use crate::ring::{SnapshotError, snapshot};

/// Sweeps `dir` for dead runs of `name`; returns the recovered stems.
pub fn sweep(dir: &Path, name: &str, keep_tails: usize) -> Vec<String> {
    let mut recovered = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return recovered;
    };
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        let Some(stem) = parse_ring_stem(name, file_name) else {
            continue;
        };
        let path = entry.path();
        if recover_one(&path, &stem) {
            recovered.push(stem);
        }
    }
    prune_tails(dir, name, keep_tails);
    recovered
}

/// Snapshots one dead ring into its crash tail and deletes the ring.
/// Returns false when the run is alive, the ring is corrupt, or IO failed
/// (the ring stays for the next sweep).
fn recover_one(ring_path: &Path, stem: &str) -> bool {
    let Ok(file) = OpenOptions::new().read(true).write(true).open(ring_path) else {
        return false;
    };
    // Acquiring the exclusive lock proves no live owner holds it. A live
    // run's lock attempt fails with WouldBlock (or any other error).
    if file.try_lock_exclusive().is_err() {
        return false;
    }
    let lines = match snapshot(ring_path) {
        Ok(lines) => lines,
        Err(SnapshotError::Corrupt | SnapshotError::Io) => return false,
    };
    if !lines.is_empty() {
        let crash_path = ring_path.with_file_name(crash_file_name(stem));
        let mut body = format!(
            "--- recovered crash tail: {} line(s) from {stem}.log.ring ---\n",
            lines.len()
        );
        for line in &lines {
            body.push_str(line);
            body.push('\n');
        }
        if std::fs::write(&crash_path, body).is_err() {
            return false; // keep the ring for a later retry
        }
    }
    let _ = std::fs::remove_file(ring_path);
    true
}

/// Keeps the newest `keep` recovered tails of `name`, deletes the rest.
fn prune_tails(dir: &Path, name: &str, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut tails: Vec<(String, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        if let Some(stem) = parse_crash_stem(name, file_name) {
            tails.push((stem, entry.path()));
        }
    }
    // Fixed-width stamps sort chronologically as strings; pid breaks ties.
    tails.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in tails.into_iter().skip(keep) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::ring::Ring;

    fn test_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("redox_sweep_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn dead_ring_is_recovered_and_deleted() {
        let dir = test_dir("dead");
        let stem = crate::names::run_stem("app", "261215-120000", 777);
        let ring_path = dir.join(crate::names::ring_file_name(&stem));
        {
            let ring = Ring::create(&ring_path, 777).unwrap();
            ring.write_line(1, "last words");
        }
        let recovered = sweep(&dir, "app", 10);
        assert_eq!(recovered, std::slice::from_ref(&stem));
        assert!(!ring_path.exists(), "ring deleted after recovery");
        let crash =
            std::fs::read_to_string(dir.join(crate::names::crash_file_name(&stem))).unwrap();
        assert!(crash.contains("last words"), "{crash}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_ring_is_left_alone() {
        let dir = test_dir("live");
        let stem = crate::names::run_stem("app", "261215-120000", 888);
        let ring_path = dir.join(crate::names::ring_file_name(&stem));
        let ring = Ring::create(&ring_path, 888).unwrap();
        ring.write_line(1, "still running");
        let lock_file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&ring_path)
            .unwrap();
        lock_file.lock_exclusive().unwrap();
        let recovered = sweep(&dir, "app", 10);
        assert!(recovered.is_empty());
        assert!(ring_path.exists());
        drop(lock_file);
        drop(ring);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_ring_is_kept_for_later() {
        let dir = test_dir("corrupt");
        let stem = crate::names::run_stem("app", "261215-120000", 999);
        let ring_path = dir.join(crate::names::ring_file_name(&stem));
        std::fs::write(&ring_path, b"not a ring").unwrap();
        assert!(sweep(&dir, "app", 10).is_empty());
        assert!(
            ring_path.exists(),
            "unreadable rings are never deleted blind"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
