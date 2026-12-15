//! Hello example for `redox_render` (F14-01).
//!
//! Run: `cargo run -p redox_render --example hello_redox_render --release`

#![allow(clippy::unwrap_used)]

use redox_render::profiler::{PROFILER_FEATURES, durations};

fn main() {
    // Headless hello: the timestamp-profiler math needs no device.
    let timings = durations(&["shadows", "forward"], &[1_000, 3_500, 4_000], 1_000.0);
    for t in &timings {
        println!("{} {:.3} ms", t.label, t.ms);
    }
    println!("profiler features required: {:?}", PROFILER_FEATURES);
}
