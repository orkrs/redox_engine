//! Hello example for `redox_audio` (F14-01).
//!
//! Run: `cargo run -p redox_audio --example hello_redox_audio --release`

#![allow(clippy::unwrap_used)]

use redox_audio::AudioContext;

fn main() {
    // Headless-safe: creating the context must not require a device.
    let mut audio = AudioContext::new();
    audio.set_master_volume(0.5);
    println!("audio context created; master volume set to 0.5");
}
