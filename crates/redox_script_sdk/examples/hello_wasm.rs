//! Hello-wasm guest: the reference `redox_script_sdk` gameplay script (F14-01).
//!
//! One module demonstrating both host surfaces a gameplay script normally
//! needs: raw inputs + events/commands (coin pickup) and named actions
//! (analog move, jump edges via outputs/events).
//!
//! Build: `cargo build -p redox_script_sdk --example hello_wasm --target wasm32-unknown-unknown --release`
//! writes `hello_wasm.wasm` for `redox_script` to load; the host test powering
//! it is `redox_script/tests/sdk_example.rs`.
//!
//! Contract:
//! - Inputs `px`, `pz`, `radius` (set before every update): an untaken coin
//!   strictly inside the radius is taken once — event `coin` (value = index)
//!   plus system command `sys.spawn.sparkle` at the coin position.
//! - Action `move` (analog level): `x += move * dt * SPEED`, published as
//!   output `x`.
//! - Action `jump` edges: `jumped` on press, `landed` on release, value = x.

#![cfg_attr(target_arch = "wasm32", no_std)]

use core::sync::atomic::{AtomicU32, Ordering};

/// Coin positions on the ground plane (x, z).
const COINS: [(f32, f32); 3] = [(2.0, 0.0), (5.0, 1.0), (-3.0, 4.0)];
/// Horizontal speed at full analog deflection, units per second.
const SPEED: f32 = 4.0;

/// One bit per coin: set when the coin has been taken.
static TAKEN: AtomicU32 = AtomicU32::new(0);
/// Current x position, stored as f32 bits.
static X_BITS: AtomicU32 = AtomicU32::new(0);

redox_script_sdk::script!(update);

fn update(dt: f32) {
    // Named-action movement (persists until the host overwrites the level).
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

    // Coin pickup on raw inputs (squared-distance test, no sqrt needed).
    let (px, pz) = (redox_script_sdk::input("px"), redox_script_sdk::input("pz"));
    let radius = redox_script_sdk::input("radius");
    if radius <= 0.0 {
        return;
    }
    for (index, &(cx, cz)) in COINS.iter().enumerate() {
        let bit = 1u32 << index;
        if TAKEN.load(Ordering::Relaxed) & bit != 0 {
            continue;
        }
        let (dx, dz) = (px - cx, pz - cz);
        if dx * dx + dz * dz < radius * radius {
            TAKEN.fetch_or(bit, Ordering::Relaxed);
            redox_script_sdk::emit("coin", index as f32);
            redox_script_sdk::system_command("spawn.sparkle", cx, 0.0, cz);
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo<'_>) -> ! {
    core::arch::wasm32::unreachable()
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {}
