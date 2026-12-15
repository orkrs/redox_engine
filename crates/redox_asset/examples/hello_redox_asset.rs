//! Hello example for `redox_asset` (F14-01).
//!
//! Run: `cargo run -p redox_asset --example hello_redox_asset --release`

#![allow(clippy::unwrap_used)]

use redox_asset::guid::content_hash;
use redox_asset::pak::{PakReader, PakWriter};

fn main() {
    // Content hash (xxHash64) over a small payload.
    println!("hash(hello) = {:#x}", content_hash(b"hello"));

    // Pak write/read roundtrip in a temp file.
    let path = std::env::temp_dir().join(format!("redox_hello_asset_{}.pak", std::process::id()));
    let mut writer = PakWriter::new();
    writer
        .add_uncompressed("greeting.txt", b"hello pak".to_vec())
        .unwrap();
    writer.write_to(&path).unwrap();
    let reader = PakReader::open(&path).unwrap();
    let bytes = reader.read("greeting.txt").unwrap();
    println!("roundtrip = {:?}", String::from_utf8_lossy(&bytes));
    let _ = std::fs::remove_file(&path);
}
