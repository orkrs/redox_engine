//! Hello example for `redox_vfx` (F14-01).
//!
//! Run: `cargo run -p redox_vfx --example hello_redox_vfx --release`

#![allow(clippy::unwrap_used)]

use redox_math::Vec3;
use redox_vfx::{ParticleEmitter, ParticleSystem};

fn main() {
    let mut system = ParticleSystem::with_capacity(1024);
    let mut emitter = ParticleEmitter {
        max_particles: 256,
        spawn_rate: 120.0,
        lifetime: 1.5,
        initial_speed: 3.0,
        size: 0.1,
        color: Vec3::new(1.0, 0.6, 0.2),
        spread: 0.4,
        accumulator: 0.0,
        alive: 0,
        owner_id: 0,
    };
    let spawned = system.spawn_from_emitter(&mut emitter, 0.5, Vec3::ZERO, Vec3::Y);
    system.tick(1.0 / 60.0);
    println!(
        "spawned {spawned}, alive after tick = {}",
        system.alive_count()
    );
}
