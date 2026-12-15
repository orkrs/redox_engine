//! Hello example for `redox_ecs` (F14-01).
//!
//! Run: `cargo run -p redox_ecs --example hello_redox_ecs --release`

#![allow(clippy::unwrap_used)]

use redox_ecs::World;

#[derive(Clone, Copy)]
struct Position(f32);
#[derive(Clone, Copy)]
struct Velocity(f32);

fn main() {
    let mut world = World::new();
    for i in 0..100 {
        world.spawn_bundle((Position(i as f32), Velocity(1.0)));
    }
    let mut total = 0.0f32;
    for (pos, vel) in world.query::<(&Position, &Velocity)>().iter(&world) {
        total += pos.0 + vel.0;
    }
    println!("summed 100 entities: {total}");
    assert_eq!(total, (0..100).map(|i| i as f32 + 1.0).sum::<f32>());
}
