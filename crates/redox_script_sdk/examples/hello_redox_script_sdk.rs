//! Hello example for `redox_script_sdk` (F14-01).
//!
//! Run: `cargo run -p redox_script_sdk --example hello_redox_script_sdk --release`

#![allow(clippy::unwrap_used)]

/// Stand-in update for the host build; on wasm32 the script! macro exports
/// it as the guest entry point.
fn update(_dt: f32) {}

redox_script_sdk::script!(update);

fn main() {
    println!(
        "redox_script_sdk guest surface (input/action/emit) — build for wasm32 to run as a script"
    );
}
