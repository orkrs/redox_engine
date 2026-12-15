//! Hello example for `redox_physics` (F14-01).
//!
//! Run: `cargo run -p redox_physics --example hello_redox_physics --release`

#![allow(clippy::unwrap_used)]

use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};
use redox_ecs::World;
use redox_math::{Transform, Vec3};
use redox_physics::context::PhysicsContext;
use redox_physics::sync::{sync_from_physics, sync_to_physics, tick_physics};
use redox_physics::{Collider, RigidBody};

fn spawn_body(
    world: &mut World,
    translation: Vec3,
    body: RigidBodyBuilder,
    collider: ColliderBuilder,
) -> redox_ecs::Entity {
    let e = world.spawn();
    world.add_component(e, Transform::from_translation(translation));
    let mut phys = world.remove_resource::<PhysicsContext>().unwrap();
    let (bh, cols) = phys
        .add_rigid_body(e, body.translation(translation), vec![collider])
        .unwrap();
    world.insert_resource(phys);
    world.add_component(e, RigidBody { handle: bh });
    world.add_component(e, Collider { handle: cols[0] });
    e
}

fn main() {
    let mut world = World::new();
    world.insert_resource(PhysicsContext::new(Vec3::new(0.0, -9.81, 0.0)));
    // Static floor and a dynamic ball dropped from 3 m.
    spawn_body(
        &mut world,
        Vec3::new(0.0, -0.5, 0.0),
        RigidBodyBuilder::fixed(),
        ColliderBuilder::cuboid(10.0, 0.5, 10.0),
    );
    let ball = spawn_body(
        &mut world,
        Vec3::new(0.0, 3.0, 0.0),
        RigidBodyBuilder::dynamic(),
        ColliderBuilder::ball(0.5),
    );
    for _ in 0..120 {
        sync_to_physics(&mut world);
        tick_physics(&mut world, 1.0 / 60.0);
        sync_from_physics(&mut world);
    }
    let y = world
        .get_component::<Transform>(ball)
        .unwrap()
        .translation
        .y;
    println!("ball rests at y = {y:.2} (floor top at 0, radius 0.5)");
    assert!(y > 0.4 && y < 0.6, "ball should rest on the floor, y={y}");
}
