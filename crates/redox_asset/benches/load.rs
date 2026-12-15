//! Asset-load micro-benchmarks (F12-05): `cargo bench -p redox_asset --bench load`.
//!
//! Pak open/read (the manual index path), in-memory glTF load, PNG decode and
//! content hashing. Filesystem fixtures are built once in setup; the timed
//! closures work on bytes or on the already-open reader.

use std::hint::black_box;
use std::io::Cursor;
use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};
use redox_asset::guid::content_hash;
use redox_asset::loader::{AssetLoader, GltfLoader, ImageLoader};
use redox_asset::pak::{PakReader, PakWriter};

const ENTRIES: usize = 1_000;
const ENTRY_BYTES: usize = 1_024;

fn pak_path() -> PathBuf {
    std::env::temp_dir().join(format!("redox_asset_bench_load_{}.pak", std::process::id()))
}

fn build_pak() -> PathBuf {
    let path = pak_path();
    let mut writer = PakWriter::new();
    for i in 0..ENTRIES {
        let bytes: Vec<u8> = (0..ENTRY_BYTES)
            .map(|j| ((i * 31 + j) % 256) as u8)
            .collect();
        writer
            .add_uncompressed(&format!("entry{i:04}"), bytes)
            .unwrap();
    }
    writer.write_to(&path).unwrap();
    path
}

fn bench_pak(c: &mut Criterion) {
    let mut group = c.benchmark_group("asset_load");
    let path = build_pak();
    group.bench_function(format!("pak_open_{ENTRIES}"), |b| {
        b.iter(|| black_box(PakReader::open(black_box(&path)).unwrap()));
    });
    let reader = PakReader::open(&path).unwrap();
    group.bench_function("pak_read_entry", |b| {
        b.iter(|| black_box(reader.read(black_box("entry0500")).unwrap().len()));
    });
    group.finish();
    let _ = std::fs::remove_file(&path);
}

fn bench_gltf(c: &mut Criterion) {
    // Empty-scene document: exercises the JSON import path (no buffers).
    let bytes: &[u8] = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[]}]}"#;
    let loader = GltfLoader;
    c.bench_function("gltf_load_empty_scene", |b| {
        b.iter(|| black_box(loader.load(black_box(bytes)).unwrap().meshes.len()));
    });
}

fn bench_image(c: &mut Criterion) {
    let image = image::RgbaImage::from_fn(512, 512, |x, y| {
        image::Rgba([(x % 256) as u8, (y % 256) as u8, 128, 255])
    });
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let loader = ImageLoader;
    c.bench_function("image_decode_512_png", |b| {
        b.iter(|| black_box(loader.load(black_box(&png)).unwrap().width()));
    });
}

fn bench_hash(c: &mut Criterion) {
    let corpus: Vec<u8> = (0..1024 * 1024u32)
        .map(|i| ((i * 31 + i / 251) % 256) as u8)
        .collect();
    c.bench_function("content_hash_1mib", |b| {
        b.iter(|| black_box(content_hash(black_box(&corpus))));
    });
}

#[cfg(feature = "mimalloc-global")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

criterion_group!(benches, bench_pak, bench_gltf, bench_image, bench_hash);
criterion_main!(benches);
