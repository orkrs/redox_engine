//! FlatBuffers pak index pilot (F9-08): version-3 archives round-trip, corruption is
//! rejected without panics, and an ignored release measurement feeds ADR 0016.

#![cfg(feature = "pak-fb-index")]
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use redox_asset::{PakCompression, PakReader, PakWriter};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("redox_pakfb_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn build_pak(dir: &TempDir, fb: bool, entries: usize) -> PathBuf {
    let mut writer = PakWriter::new();
    writer.set_fb_index(fb);
    writer.set_compression_mode(PakCompression::Lz4);
    for i in 0..entries {
        let name = format!("dir/file_{i:05}.txt");
        writer
            .add(&name, format!("content {i}").into_bytes())
            .unwrap();
    }
    let path = dir.0.join(if fb { "fb.pak" } else { "manual.pak" });
    writer.write_to(&path).unwrap();
    path
}

#[test]
fn fb_index_round_trips_like_the_manual_one() {
    let dir = TempDir::new("roundtrip");
    let path = build_pak(&dir, true, 64);
    let header = std::fs::read(&path).unwrap();
    assert_eq!(
        u32::from_le_bytes(header[8..12].try_into().unwrap()),
        3,
        "version 3"
    );

    let reader = PakReader::open(&path).unwrap();
    assert_eq!(reader.names().count(), 64);
    assert_eq!(reader.read("dir/file_00007.txt").unwrap(), b"content 7");
    assert_eq!(reader.read_range("dir/file_00007.txt", 8, 1).unwrap(), b"7");

    // Manual archives still open through the same reader.
    let manual = build_pak(&dir, false, 64);
    let reader = PakReader::open(&manual).unwrap();
    assert_eq!(reader.read("dir/file_00007.txt").unwrap(), b"content 7");
}

#[test]
fn fb_index_corruption_never_panics() {
    let dir = TempDir::new("corrupt");
    let path = build_pak(&dir, true, 8);
    let bytes = std::fs::read(&path).unwrap();
    let index_offset = u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as usize;
    for at in index_offset..bytes.len() {
        let mut flipped = bytes.clone();
        flipped[at] ^= 0xFF;
        let corrupt_path = dir.0.join("corrupt.pak");
        std::fs::write(&corrupt_path, &flipped).unwrap();
        if let Ok(reader) = PakReader::open(&corrupt_path) {
            for name in reader.names().collect::<Vec<_>>() {
                let _ = reader.read(name);
            }
        }
    }
    // Truncations inside the index are errors, never panics.
    for cut in index_offset..bytes.len() {
        let truncated = dir.0.join("trunc.pak");
        std::fs::write(&truncated, &bytes[..cut]).unwrap();
        let _ = PakReader::open(&truncated);
    }
}

#[test]
#[ignore = "release measurement: cargo test -p redox_asset --features pak-fb-index --release --test pak_fb fb_index_sizes_and_open_times -- --ignored --nocapture"]
fn fb_index_sizes_and_open_times() {
    let dir = TempDir::new("bench");
    for entries in [100usize, 1_000, 10_000, 50_000] {
        let manual = build_pak(&dir, false, entries);
        let fb = build_pak(&dir, true, entries);
        let manual_len = std::fs::metadata(&manual).unwrap().len();
        let fb_len = std::fs::metadata(&fb).unwrap().len();
        let timed_open = |path: &PathBuf| {
            let reps = 30;
            let start = std::time::Instant::now();
            for _ in 0..reps {
                let reader = PakReader::open(path).unwrap();
                assert_eq!(reader.names().count(), entries);
            }
            start.elapsed().as_secs_f64() * 1e3 / reps as f64
        };
        eprintln!(
            "{entries} entries: manual {manual_len} B open {:.3} ms | fb {fb_len} B open {:.3} ms",
            timed_open(&manual),
            timed_open(&fb)
        );
    }
}
