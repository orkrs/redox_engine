//! Physics lifecycle and ownership regressions (PHYS-1..3 from the audit):
//! a collider must not outlive its ECS entity, a re-added body must not leave
//! an orphan behind, Rapier-owned velocity must survive a frame of ECS sync,
//! and a position-based kinematic body must move through its next position
//! (deriving velocity) instead of teleporting.

#![allow(clippy::unwrap_used)]

use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};
use redox_ecs::{Entity, World};
use redox_math::{Transform, Vec3};
use redox_physics::{
    Collider, Kinematic, PhysicsContext, RigidBody, Velocity, sync_from_physics, sync_to_physics,
    tick_physics,
};

const DT: f32 = 1.0 / 60.0;

fn spawn_body(
    world: &mut World,
    translation: Vec3,
    body: RigidBodyBuilder,
    collider: ColliderBuilder,
) -> Entity {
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

fn raycast_none(world: &World) -> bool {
    let ctx = world.get_resource::<PhysicsContext>().unwrap();
    ctx.cast_ray_with_normal(
        Vec3::new(0.0, 5.0, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
        20.0,
        &[],
    )
    .is_none()
}

#[test]
fn collider_does_not_outlive_its_ecs_entity() {
    let mut world = World::new();
    world.insert_resource(PhysicsContext::new(Vec3::ZERO));
    let e = spawn_body(
        &mut world,
        Vec3::ZERO,
        RigidBodyBuilder::dynamic(),
        ColliderBuilder::cuboid(0.5, 0.5, 0.5),
    );
    tick_physics(&mut world, DT); // populate the broad phase for queries
    assert!(!raycast_none(&world), "collider live before despawn");

    world.despawn(e);
    sync_to_physics(&mut world);
    tick_physics(&mut world, DT);
    assert!(
        raycast_none(&world),
        "despawned entity's collider must be gone from Rapier"
    );
}

#[test]
fn readding_a_body_replaces_it_without_orphans() {
    let mut world = World::new();
    world.insert_resource(PhysicsContext::new(Vec3::ZERO));
    let e = spawn_body(
        &mut world,
        Vec3::ZERO,
        RigidBodyBuilder::dynamic(),
        ColliderBuilder::cuboid(0.5, 0.5, 0.5),
    );
    // Register a second body for the same entity, then remove it once: no
    // orphan collider may remain behind.
    {
        let mut phys = world.remove_resource::<PhysicsContext>().unwrap();
        phys.add_rigid_body(
            e,
            RigidBodyBuilder::dynamic().translation(Vec3::ZERO),
            vec![ColliderBuilder::cuboid(0.5, 0.5, 0.5)],
        )
        .unwrap();
        phys.remove_rigid_body(e).unwrap();
        world.insert_resource(phys);
    }
    assert!(raycast_none(&world), "orphan collider survived replacement");
}

#[test]
fn direct_velocity_survives_sync_and_is_published_back() {
    let mut world = World::new();
    world.insert_resource(PhysicsContext::new(Vec3::ZERO));
    let e = spawn_body(
        &mut world,
        Vec3::new(0.0, 1.0, 0.0),
        RigidBodyBuilder::dynamic(),
        ColliderBuilder::ball(0.5),
    );
    world.add_component(e, Velocity::default());
    world.begin_frame();

    // Impulse applied straight to Rapier, bypassing the ECS component.
    {
        let mut phys = world.remove_resource::<PhysicsContext>().unwrap();
        let handle = phys.get_body_handle(e).unwrap();
        phys.set_rigid_body_velocity(handle, Vec3::new(3.0, 0.0, 0.0), Vec3::ZERO);
        world.insert_resource(phys);
    }

    for _ in 0..30 {
        world.begin_frame();
        sync_to_physics(&mut world);
        tick_physics(&mut world, DT);
        sync_from_physics(&mut world);
    }

    let transform = world.get_component::<Transform>(e).unwrap();
    assert!(
        transform.translation.x > 1.0,
        "body should have travelled ~1.5m, x = {}",
        transform.translation.x
    );
    let velocity = world.get_component::<Velocity>(e).unwrap();
    assert!(
        velocity.linvel.x > 2.5 && velocity.linvel.y.abs() < 0.01,
        "published velocity = {:?}",
        velocity.linvel
    );
}

#[test]
fn kinematic_body_moves_through_next_position_and_derives_velocity() {
    let mut world = World::new();
    world.insert_resource(PhysicsContext::new(Vec3::ZERO));
    let e = spawn_body(
        &mut world,
        Vec3::ZERO,
        RigidBodyBuilder::kinematic_position_based(),
        ColliderBuilder::ball(0.5),
    );
    world.add_component(e, Kinematic);
    world.begin_frame();

    world.add_component(
        e,
        Transform::from_translation(Vec3::new(0.05, 0.0, 0.0)),
    );
    sync_to_physics(&mut world);
    {
        let phys = world.get_resource::<PhysicsContext>().unwrap();
        let handle = phys.get_body_handle(e).unwrap();
        let (pos, _) = phys.get_rigid_body_transform(handle).unwrap();
        assert!(
            pos.x < 0.01,
            "position must not teleport before the step, x = {}",
            pos.x
        );
    }

    tick_physics(&mut world, DT);
    let phys = world.get_resource::<PhysicsContext>().unwrap();
    let handle = phys.get_body_handle(e).unwrap();
    let (pos, _) = phys.get_rigid_body_transform(handle).unwrap();
    assert!((pos.x - 0.05).abs() < 0.01, "body should reach next pose, x = {pos:?}");
    let (linvel, _) = phys.rigid_body_velocity(handle).unwrap();
    assert!(
        linvel.x > 2.0,
        "derived kinematic velocity should be ~3 m/s, got {}",
        linvel.x
    );
}
