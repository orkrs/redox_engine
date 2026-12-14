//! Movement + jump on named input actions written with `redox_script_sdk` (F6-02).
//!
//! Build: `cargo build -p redox_script_sdk --example actions --target wasm32-unknown-unknown --release`.
//!
//! Contract: the host sets action state before every update through
//! `ScriptRuntime::set_action_state`:
//! - `move`: analog axis level (persists until overwritten),
//! - `jump`: digital action — `value` is its level, `pressed`/`released` are
//!   one-update edge pulses. `jumped` is emitted exactly once per press.
//!
//! The script integrates `x += move * dt * SPEED`, publishes it as output
//! `x`, and emits `jumped`/`landed` events with the current x on the
//! respective edges.

#![cfg_attr(target_arch = "wasm32", no_std)]

use core::sync::atomic::{AtomicU32, Ordering};

/// Horizontal speed at full analog deflection, units per second.
const SPEED: f32 = 4.0;

/// Current x position, stored as f32 bits (each instance has its own memory).
static X_BITS: AtomicU32 = AtomicU32::new(0);

redox_script_sdk::script!(update);

fn update(dt: f32) {
    let x = f32::from_bits(X_BITS.load(Ordering::Relaxed))
        + redox_script_sdk::action("move") * dt * SPEED;
    X_BITS.store(x.to_bits(), Ordering::Relaxed);
    redox_script_sdk::output("x", x);
    if redox_script_sdk::action_pressed("jump") {
        redox_script_sdk::emit("jumped", x);
    }
    if redox_script_sdk::action_released("jump") {
        redox_script_sdk::emit("landed", x);
    }
}

#[cfg(target_arch = "wasm32")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {}
