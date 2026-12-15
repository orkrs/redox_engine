//! External `ktx` tool path (F9-06): gated on `REDOX_KTX_BIN` pointing at the pinned
//! KTX-Software v4.4.2 binary; without it the test skips (arg mapping is unit-tested in
//! `redox_cook::texture`).

#![allow(clippy::unwrap_used)]

use redox_asset::{AssetLoader, Ktx2Loader};
use redox_cook::texture::{Shape, TextureJob, run_texture};

#[test]
fn ktx_tool_encodes_a_loadable_file() {
    let Ok(bin) = std::env::var("REDOX_KTX_BIN") else {
        eprintln!("REDOX_KTX_BIN unset; skipping ktx tool test");
        return;
    };
    if bin.is_empty() {
        eprintln!("REDOX_KTX_BIN empty; skipping ktx tool test");
        return;
    }
    let dir = std::env::temp_dir().join(format!("redox_cook_ktx_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let png = dir.join("in.png");
    image::RgbaImage::from_fn(16, 16, |x, y| {
        image::Rgba([x as u8 * 16, y as u8 * 16, 7, 255])
    })
    .save(&png)
    .unwrap();
    let out = dir.join("out.ktx2");
    let job = TextureJob {
        out: out.clone(),
        inputs: vec![png],
        etc1s: false,
        linear: false,
        no_mips: false,
        no_zstd: false,
        via_ktx: true,
        shape: Shape::Flat,
    };
    let size = run_texture(&job).expect("ktx encode");
    assert!(size > 0);
    let bytes = std::fs::read(&out).unwrap();
    let tex = Ktx2Loader::default().load(&bytes).expect("output loads");
    assert_eq!(tex.width, 16);
    let _ = std::fs::remove_dir_all(&dir);
}
