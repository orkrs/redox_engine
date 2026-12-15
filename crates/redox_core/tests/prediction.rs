//! Input prediction over the deterministic loopback wire (NET-03 acceptance):
//! the local player reacts in the input tick, client and server agree after a
//! scripted run, server pushes reconcile without visible snaps, loss is covered
//! by redundancy, future inputs are ignored, and speed wishes are clamped.

#![allow(clippy::unwrap_used)]

use std::time::Duration;

use rapier3d::prelude::{ColliderBuilder, RigidBodyBuilder};
use redox_core::{
    CharacterInputWire, InputPacket, LocalPlayer, PREDICT_DT, PendingInput, PredictionClientState,
    PredictionServerState, ReplicationClientState, prediction_client_system,
    prediction_server_system,
};
use redox_ecs::World;
use redox_math::{Transform, Vec3};
use redox_net::{
    Channel, ClientId, LoopbackConditions, LoopbackTransport, LoopbackWire, NetClient, NetServer,
    encode,
};
use redox_physics::sync::tick_physics;
use redox_physics::{
    CharacterController, CharacterInput, Collider, Kinematic, PhysicsContext, RigidBody,
};

const TICK: Duration = Duration::from_millis(33);

fn spawn_player(world: &mut World) -> redox_ecs::Entity {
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
        entity
    };
    spawn(
        world,
        -0.5,
        RigidBodyBuilder::fixed(),
        ColliderBuilder::cuboid(30.0, 0.5, 30.0),
    );
    let player = spawn(
        world,
        2.0,
        RigidBodyBuilder::kinematic_position_based(),
        ColliderBuilder::capsule_y(0.4, 0.3),
    );
    world.add_component(player, Kinematic);
    world.add_component(player, CharacterController::default());
    // Land through the classic API so both worlds start grounded identically.
    for _ in 0..30 {
        tick_physics(world, PREDICT_DT);
    }
    player
}

struct Harness {
    server_world: World,
    server_player: redox_ecs::Entity,
    client_world: World,
    client_player: redox_ecs::Entity,
    tick: u64,
}

fn harness(conditions: LoopbackConditions) -> Harness {
    let wire = LoopbackWire::new(conditions);
    let mut server_world = World::new();
    server_world.insert_resource(PhysicsContext::new(Vec3::new(0.0, -9.81, 0.0)));
    let server_player = spawn_player(&mut server_world);
    let mut server_state = PredictionServerState::default();
    server_state.players.insert(ClientId(1), server_player);
    server_world.insert_resource(NetServer::new(wire.server()));
    server_world.insert_resource(server_state);

    let mut client_world = World::new();
    client_world.insert_resource(PhysicsContext::new(Vec3::new(0.0, -9.81, 0.0)));
    let client_player = spawn_player(&mut client_world);
    client_world.insert_resource(NetClient::new(wire.client(ClientId(1))));
    client_world.insert_resource(LocalPlayer(client_player));
    client_world.insert_resource(PredictionClientState::new());
    client_world.insert_resource(ReplicationClientState::default());

    let mut harness = Harness {
        server_world,
        server_player,
        client_world,
        client_player,
        tick: 0,
    };
    // Connect both transports before the scripted run.
    for _ in 0..3 {
        harness.step_input(CharacterInput::idle(0));
    }
    harness
}

impl Harness {
    fn step_input(&mut self, input: CharacterInput) {
        self.tick += 1;
        self.client_world.insert_resource(PendingInput(Some(input)));
        if let Some(client) = self
            .client_world
            .get_resource_mut::<NetClient<LoopbackTransport>>()
        {
            client.poll(TICK);
        }
        prediction_client_system::<LoopbackTransport>(&mut self.client_world);
        if let Some(server) = self
            .server_world
            .get_resource_mut::<NetServer<LoopbackTransport>>()
        {
            server.poll(TICK);
        }
        prediction_server_system::<LoopbackTransport>(&mut self.server_world);
    }

    fn server_pos(&self) -> Vec3 {
        self.server_world
            .get_component::<Transform>(self.server_player)
            .unwrap()
            .translation
    }

    fn client_pos(&self) -> Vec3 {
        self.client_world
            .get_component::<Transform>(self.client_player)
            .unwrap()
            .translation
    }
}

fn scripted(tick: u64) -> CharacterInput {
    let wish = if tick <= 200 {
        Vec3::new(0.05, 0.0, 0.0)
    } else if tick <= 400 {
        Vec3::new(0.0, 0.0, 0.04)
    } else {
        Vec3::ZERO
    };
    CharacterInput {
        tick: 0,
        wish,
        jump: tick == 100,
    }
}

fn latency_conditions(loss: f64) -> LoopbackConditions {
    LoopbackConditions {
        latency: Duration::from_millis(60),
        jitter: Duration::from_millis(10),
        loss,
        duplicate: 0.0,
        seed: 7,
    }
}

fn run_script(h: &mut Harness, ticks: u64) {
    for tick in 1..=ticks {
        h.step_input(scripted(tick));
    }
    for _ in 0..90 {
        h.step_input(CharacterInput::idle(0));
    }
}

#[test]
fn the_local_player_reacts_to_input_in_the_same_tick() {
    let mut h = harness(latency_conditions(0.0));
    for _ in 0..5 {
        h.step_input(CharacterInput {
            tick: 0,
            wish: Vec3::new(0.05, 0.0, 0.0),
            jump: false,
        });
    }
    assert!(
        h.client_pos().x > 0.1,
        "client predicted movement immediately: {}",
        h.client_pos().x
    );
    assert!(
        h.server_pos().x < h.client_pos().x,
        "server still lagging behind prediction: server {} client {}",
        h.server_pos().x,
        h.client_pos().x
    );
}

#[test]
fn the_client_and_the_server_agree_after_a_run() {
    let mut h = harness(latency_conditions(0.0));
    run_script(&mut h, 600);
    let delta = (h.client_pos() - h.server_pos()).length();
    assert!(
        delta < 0.02,
        "client/server agree within 2 cm, delta {delta}"
    );
}

#[test]
fn lost_input_packets_are_covered_by_redundancy() {
    let mut h = harness(latency_conditions(0.2));
    run_script(&mut h, 600);
    let delta = (h.client_pos() - h.server_pos()).length();
    assert!(
        delta < 0.05,
        "20% loss covered by redundancy, delta {delta}"
    );
}

#[test]
fn a_server_side_push_is_reconciled_without_a_visible_snap_over_the_threshold() {
    let mut h = harness(latency_conditions(0.0));
    run_script(&mut h, 300);
    let client_after = |h: &Harness| h.client_pos().x;
    let mut previous = client_after(&h);
    // Server shoves the player 0.3 m sideways between ticks.
    {
        let mut phys = h.server_world.remove_resource::<PhysicsContext>().unwrap();
        let t = h
            .server_world
            .get_component_mut::<Transform>(h.server_player)
            .unwrap();
        t.translation.x += 0.3;
        let pos = t.translation;
        let rot = t.rotation;
        let handle = h
            .server_world
            .get_component::<RigidBody>(h.server_player)
            .unwrap()
            .handle;
        phys.set_rigid_body_transform(handle, pos, rot);
        h.server_world.insert_resource(phys);
    }
    let mut max_jump = 0.0f32;
    for _ in 0..120 {
        h.step_input(CharacterInput::idle(0));
        let now = client_after(&h);
        max_jump = max_jump.max((now - previous).abs());
        previous = now;
    }
    let delta = (h.client_pos() - h.server_pos()).length();
    assert!(delta < 0.02, "converged after push, delta {delta}");
    assert!(
        max_jump <= 0.12,
        "no visible snap over the threshold: max per-tick jump {max_jump} m"
    );
}

#[test]
fn the_server_ignores_inputs_from_the_future() {
    let mut h = harness(latency_conditions(0.0));
    for _ in 0..10 {
        h.step_input(CharacterInput::idle(0));
    }
    let before = h.server_pos();
    // Inject a far-future input packet directly, bypassing client prediction.
    let packet = InputPacket {
        tick: 10_000,
        inputs: vec![CharacterInputWire {
            tick: 10_000,
            wish: [1.0, 0.0, 0.0],
            jump: true,
        }],
    };
    let bytes = encode(&packet).unwrap();
    h.client_world
        .get_resource_mut::<NetClient<LoopbackTransport>>()
        .unwrap()
        .send(Channel::Unreliable, &bytes)
        .unwrap();
    for _ in 0..30 {
        h.step_input(CharacterInput::idle(0));
    }
    assert_eq!(
        h.server_pos().to_array(),
        before.to_array(),
        "far-future input must not move the server player"
    );
}

#[test]
fn a_cheating_speed_input_is_clamped_by_the_server() {
    let mut h = harness(latency_conditions(0.0));
    for _ in 0..60 {
        h.step_input(CharacterInput {
            tick: 0,
            wish: Vec3::new(100.0, 0.0, 0.0),
            jump: false,
        });
    }
    let server_x = h.server_pos().x;
    assert!(
        server_x <= 8.0 * 2.0 + 0.3,
        "server clamped the wish speed: x={server_x} after 2 s at max 8 m/s"
    );
    for _ in 0..90 {
        h.step_input(CharacterInput::idle(0));
    }
    let delta = (h.client_pos() - h.server_pos()).length();
    assert!(
        delta < 0.05,
        "client re-converges after cheating stops: {delta}"
    );
}

#[test]
fn standing_on_a_moving_platform_stays_in_sync() {
    // Both worlds get the same moving platform (kinematic slab sliding +x); the
    // platform carry in step_character must keep prediction and server together.
    fn platform_world() -> (World, redox_ecs::Entity, redox_ecs::Entity) {
        let mut world = World::new();
        world.insert_resource(PhysicsContext::new(Vec3::new(0.0, -9.81, 0.0)));
        let spawn =
            |world: &mut World, y: f32, body: RigidBodyBuilder, collider: ColliderBuilder| {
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
                entity
            };
        let platform = spawn(
            &mut world,
            -0.1,
            RigidBodyBuilder::kinematic_position_based(),
            ColliderBuilder::cuboid(4.0, 0.1, 4.0),
        );
        let player = spawn(
            &mut world,
            2.0,
            RigidBodyBuilder::kinematic_position_based(),
            ColliderBuilder::capsule_y(0.4, 0.3),
        );
        world.add_component(player, Kinematic);
        world.add_component(player, CharacterController::default());
        for _ in 0..30 {
            tick_physics(&mut world, PREDICT_DT);
        }
        (world, player, platform)
    }

    fn move_platform(world: &mut World, platform: redox_ecs::Entity, dx: f32) {
        let mut phys = world.remove_resource::<PhysicsContext>().unwrap();
        let t = world.get_component_mut::<Transform>(platform).unwrap();
        t.translation.x += dx;
        let (pos, rot) = (t.translation, t.rotation);
        let handle = world.get_component::<RigidBody>(platform).unwrap().handle;
        phys.set_rigid_body_transform(handle, pos, rot);
        world.insert_resource(phys);
    }

    let wire = LoopbackWire::new(latency_conditions(0.0));
    let (mut server_world, server_player, server_platform) = platform_world();
    let mut server_state = PredictionServerState::default();
    server_state.players.insert(ClientId(1), server_player);
    server_world.insert_resource(NetServer::new(wire.server()));
    server_world.insert_resource(server_state);

    let (mut client_world, client_player, client_platform) = platform_world();
    client_world.insert_resource(NetClient::new(wire.client(ClientId(1))));
    client_world.insert_resource(LocalPlayer(client_player));
    client_world.insert_resource(PredictionClientState::new());
    client_world.insert_resource(ReplicationClientState::default());

    for _ in 0..3 {
        move_platform(&mut server_world, server_platform, 0.0);
        move_platform(&mut client_world, client_platform, 0.0);
        client_world.insert_resource(PendingInput(Some(CharacterInput::idle(0))));
        client_world
            .get_resource_mut::<NetClient<LoopbackTransport>>()
            .unwrap()
            .poll(TICK);
        prediction_client_system::<LoopbackTransport>(&mut client_world);
        server_world
            .get_resource_mut::<NetServer<LoopbackTransport>>()
            .unwrap()
            .poll(TICK);
        prediction_server_system::<LoopbackTransport>(&mut server_world);
    }
    for _ in 0..120 {
        move_platform(&mut server_world, server_platform, 0.01);
        move_platform(&mut client_world, client_platform, 0.01);
        client_world.insert_resource(PendingInput(Some(CharacterInput::idle(0))));
        client_world
            .get_resource_mut::<NetClient<LoopbackTransport>>()
            .unwrap()
            .poll(TICK);
        prediction_client_system::<LoopbackTransport>(&mut client_world);
        server_world
            .get_resource_mut::<NetServer<LoopbackTransport>>()
            .unwrap()
            .poll(TICK);
        prediction_server_system::<LoopbackTransport>(&mut server_world);
    }
    // Platform stops; the visual rollback offset settles out over ~3 s of idle ticks.
    for _ in 0..90 {
        client_world.insert_resource(PendingInput(Some(CharacterInput::idle(0))));
        client_world
            .get_resource_mut::<NetClient<LoopbackTransport>>()
            .unwrap()
            .poll(TICK);
        prediction_client_system::<LoopbackTransport>(&mut client_world);
        server_world
            .get_resource_mut::<NetServer<LoopbackTransport>>()
            .unwrap()
            .poll(TICK);
        prediction_server_system::<LoopbackTransport>(&mut server_world);
    }

    let server_x = server_world
        .get_component::<Transform>(server_player)
        .unwrap()
        .translation
        .x;
    let client_x = client_world
        .get_component::<Transform>(client_player)
        .unwrap()
        .translation
        .x;
    assert!(
        server_x > 1.0,
        "platform carried the server player: x={server_x}"
    );
    assert!(
        (client_x - server_x).abs() < 0.01,
        "client stayed in sync on the moving platform: client {client_x} server {server_x}"
    );
}
