//! Determinism of the extracted character step (NET-03 step 2): two identically
//! built worlds fed identical inputs must stay bit-identical, and the classic
//! `move_character_controllers` API must match the pure step.

#![allow(clippy::unwrap_used)]

use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};
use redox_ecs::World;
use redox_math::{Quat, Transform, Vec3};
use redox_physics::sync::tick_physics;
use redox_physics::{
    CharacterController, CharacterInput, CharacterState, Collider, Kinematic, PhysicsContext,
    RigidBody, step_character,
};

const DT: f32 = 1.0 / 30.0;

/// Builds a floor at y<=0 and a capsule player dropped from y=2, in the same spawn
/// order every time. Returns (world, player entity, body handle, collider handle).
fn arena() -> (
    World,
    redox_ecs::Entity,
    rapier3d::prelude::RigidBodyHandle,
    rapier3d::prelude::ColliderHandle,
) {
    let mut world = World::new();
    world.insert_resource(PhysicsContext::new(Vec3::new(0.0, -9.81, 0.0)));
    let spawn = |world: &mut World, y: f32, body: RigidBodyBuilder, collider: ColliderBuilder| {
        let entity = world.spawn();
        world.add_component(entity, Transform::from_translation(Vec3::new(0.0, y, 0.0)));
        let mut phys = world.remove_resource::<PhysicsContext>().unwrap();
        let (bh, cols) = phys
            .add_rigid_body(
                entity,
                body.translation(Vec3::new(0.0, y, 0.0)),
                vec![collider],
            )
            .unwrap();
        world.insert_resource(phys);
        world.add_component(entity, RigidBody { handle: bh });
        world.add_component(entity, Collider { handle: cols[0] });
        (entity, bh, cols[0])
    };
    let _floor = spawn(
        &mut world,
        -0.5,
        RigidBodyBuilder::fixed(),
        ColliderBuilder::cuboid(20.0, 0.5, 20.0),
    );
    let (player, bh, ch) = spawn(
        &mut world,
        2.0,
        RigidBodyBuilder::kinematic_position_based(),
        ColliderBuilder::capsule_y(0.4, 0.3),
    );
    world.add_component(player, Kinematic);
    world.add_component(player, CharacterController::default());
    (world, player, bh, ch)
}

fn scripted_input(tick: u64) -> CharacterInput {
    let wish = if tick < 200 {
        Vec3::new(0.05, 0.0, 0.0)
    } else if tick < 400 {
        Vec3::new(0.0, 0.0, 0.04)
    } else {
        Vec3::new(-0.03, 0.0, 0.02)
    };
    CharacterInput {
        tick,
        wish,
        jump: tick == 100,
    }
}

#[test]
fn the_same_inputs_produce_bitwise_identical_states_twice() {
    let run = || {
        let (mut world, player, bh, ch) = arena();
        // Let the character land through the classic API first (also covers its path).
        for _ in 0..30 {
            tick_physics(&mut world, DT);
        }
        let phys = world.get_resource::<PhysicsContext>().unwrap();
        let controller = world.get_component::<CharacterController>(player).unwrap();
        let transform = world.get_component::<Transform>(player).unwrap();
        let settings = controller.settings;
        let gravity = controller.gravity;
        let jump_speed = controller.jump_speed;
        let mut state = CharacterState::from_controller(transform, controller);
        let mut history = Vec::new();
        for tick in 0..600u64 {
            let next = step_character(
                phys,
                bh,
                ch,
                &settings,
                gravity,
                jump_speed,
                &state,
                &scripted_input(tick),
                DT,
            )
            .expect("collider exists");
            state = next;
            history.push((
                (
                    state.translation.x.to_bits(),
                    state.translation.y.to_bits(),
                    state.translation.z.to_bits(),
                ),
                state.vertical_velocity.to_bits(),
                state.grounded,
            ));
        }
        history
    };
    // A wall-clock gap between the two runs must not matter (the step reads no clock).
    let first = run();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let second = run();
    assert_eq!(first, second);
}

#[test]
fn a_jump_input_produces_the_same_arc_each_time() {
    let arc = |start_grounded: bool| {
        let (mut world, player, bh, ch) = arena();
        for _ in 0..30 {
            tick_physics(&mut world, DT);
        }
        let phys = world.get_resource::<PhysicsContext>().unwrap();
        let controller = world.get_component::<CharacterController>(player).unwrap();
        let transform = world.get_component::<Transform>(player).unwrap();
        let settings = controller.settings;
        let mut state = CharacterState::from_controller(transform, controller);
        state.grounded = start_grounded;
        let mut arc = Vec::new();
        for tick in 0..40u64 {
            state = step_character(
                phys,
                bh,
                ch,
                &settings,
                state.grounded.then_some(20.0).unwrap_or(20.0),
                7.0,
                &state,
                &CharacterInput {
                    tick,
                    wish: Vec3::ZERO,
                    jump: tick == 0,
                },
                DT,
            )
            .unwrap();
            arc.push(state.translation.y.to_bits());
        }
        arc
    };
    assert_eq!(
        arc(true),
        arc(true),
        "identical jump arcs from grounded starts"
    );
}

#[test]
fn the_old_api_matches_the_new_step() {
    // World A: classic API (desired_translation + jump()).
    let (mut world_a, player_a, _, _) = arena();
    for _ in 0..30 {
        tick_physics(&mut world_a, DT);
    }
    // World B: pure step with equivalent inputs from the same landed state.
    let (mut world_b, player_b, bh, ch) = arena();
    for _ in 0..30 {
        tick_physics(&mut world_b, DT);
    }

    let phys_b = world_b.get_resource::<PhysicsContext>().unwrap();
    let controller_b = world_b
        .get_component::<CharacterController>(player_b)
        .unwrap();
    let transform_b = world_b.get_component::<Transform>(player_b).unwrap();
    let settings = controller_b.settings;
    let gravity = controller_b.gravity;
    let jump_speed = controller_b.jump_speed;
    let mut state_b = CharacterState::from_controller(transform_b, controller_b);

    for tick in 0..120u64 {
        let input = scripted_input(tick);
        // A through the classic components.
        {
            let cc = world_a
                .get_component_mut::<CharacterController>(player_a)
                .unwrap();
            cc.desired_translation = input.wish;
            if input.jump {
                cc.jump();
            }
        }
        tick_physics(&mut world_a, DT);
        // B through the pure step.
        state_b = step_character(
            phys_b, bh, ch, &settings, gravity, jump_speed, &state_b, &input, DT,
        )
        .unwrap();
    }

    let t_a = world_a.get_component::<Transform>(player_a).unwrap();
    let c_a = world_a
        .get_component::<CharacterController>(player_a)
        .unwrap();
    assert_eq!(
        (
            t_a.translation.x.to_bits(),
            t_a.translation.y.to_bits(),
            t_a.translation.z.to_bits()
        ),
        (
            state_b.translation.x.to_bits(),
            state_b.translation.y.to_bits(),
            state_b.translation.z.to_bits()
        ),
        "classic API and pure step agree bitwise"
    );
    assert_eq!(
        (
            t_a.rotation.x.to_bits(),
            t_a.rotation.y.to_bits(),
            t_a.rotation.z.to_bits(),
            t_a.rotation.w.to_bits()
        ),
        (
            state_b.rotation.x.to_bits(),
            state_b.rotation.y.to_bits(),
            state_b.rotation.z.to_bits(),
            state_b.rotation.w.to_bits()
        )
    );
    assert_eq!(c_a.grounded, state_b.grounded);
    assert_eq!(
        c_a.vertical_velocity.to_bits(),
        state_b.vertical_velocity.to_bits()
    );
    let _ = Quat::IDENTITY;
}
