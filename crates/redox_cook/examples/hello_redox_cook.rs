//! Hello example for `redox_cook` (F14-01).
//!
//! Run: `cargo run -p redox_cook --example hello_redox_cook --release`

#![allow(clippy::unwrap_used)]

fn main() {
    // The shader gate's pure core: naga-validate a committed SPIR-V fixture.
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tiny.frag.spv");
    let bytes = std::fs::read(&fixture).expect("tiny.frag.spv fixture");
    match redox_cook::shader_check::validate_spirv_naga(&bytes) {
        Ok(()) => println!("tiny.frag.spv validates under naga ({} bytes)", bytes.len()),
        Err(e) => println!("validation failed: {e}"),
    }
}
