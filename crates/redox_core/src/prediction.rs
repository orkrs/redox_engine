//! Client-side prediction and server reconciliation for the local player (NET-03).
//!
//! The client applies each tick's input immediately through the deterministic
//! `redox_physics::step_character`, buffers `(tick, input, predicted state)`, and
//! sends the last three inputs per packet (redundancy against loss). The server
//! simulates the same inputs authoritatively (missing input repeats the last one
//! for at most 3 ticks, then idles; wish speed is clamped) and answers with the
//! state after each processed tick. On mismatch the client restores the server
//! state, replays the tail, and smooths the visual error out over ~100 ms
//! (snap beyond 0.5 m). Remote players are interpolated by NET-02, never predicted.

use std::collections::HashMap;

use redox_ecs::{Entity, World};
use redox_math::{Quat, Transform, Vec3};
use redox_net::{
    Channel, ClientId, NetClient, NetId, NetServer, PredictionBuffer, Transport, decode, encode,
    smooth_correction,
};
use redox_physics::{
    CharacterController, CharacterGround, CharacterInput, CharacterState, Collider, ColliderHandle,
    PhysicsContext, RigidBody, RigidBodyHandle, step_character,
};
use serde::{Deserialize, Serialize};

use crate::replication::ReplicationClientState;

/// Fixed prediction step (the server tick), matching `SERVER_TICK_DURATION`.
pub const PREDICT_DT: f32 = 1.0 / 30.0;
/// Wire id of [`InputPacket`].
pub const INPUT_PACKET_MSG_ID: u16 = 0xE201;
/// Wire id of [`PredictedStateMsg`].
pub const PREDICTED_STATE_MSG_ID: u16 = 0xE202;

/// One tick of movement input on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CharacterInputWire {
    /// Tick this input belongs to.
    pub tick: u64,
    /// Desired displacement for the tick.
    pub wish: [f32; 3],
    /// Jump requested this tick.
    pub jump: bool,
}

impl From<CharacterInput> for CharacterInputWire {
    fn from(input: CharacterInput) -> Self {
        Self {
            tick: input.tick,
            wish: input.wish.to_array(),
            jump: input.jump,
        }
    }
}

impl From<CharacterInputWire> for CharacterInput {
    fn from(wire: CharacterInputWire) -> Self {
        Self {
            tick: wire.tick,
            wish: Vec3::from_array(wire.wish),
            jump: wire.jump,
        }
    }
}

/// Client -> server: the newest input plus redundancy tail, on the unreliable channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InputPacket {
    /// Newest input tick in this packet.
    pub tick: u64,
    /// Last inputs, oldest first.
    pub inputs: Vec<CharacterInputWire>,
}

impl redox_net::Message for InputPacket {
    const ID: u16 = INPUT_PACKET_MSG_ID;
}

/// Server -> client: authoritative character state after processing input `tick`.
/// The ground collider crosses as a `NetId` (0 = no ground), never a raw handle.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PredictedStateMsg {
    /// Last input tick this state answers.
    pub tick: u64,
    /// World position.
    pub translation: [f32; 3],
    /// World rotation (x, y, z, w).
    pub rotation: [f32; 4],
    /// Vertical velocity.
    pub vertical_velocity: f32,
    /// Stood on ground after the step.
    pub grounded: bool,
    /// NetId of the ground collider's entity (0 = none).
    pub ground_net: u32,
    /// Ground pose recorded by the step.
    pub ground_position: [f32; 3],
    /// Ground rotation recorded by the step.
    pub ground_rotation: [f32; 4],
}

impl redox_net::Message for PredictedStateMsg {
    const ID: u16 = PREDICTED_STATE_MSG_ID;
}

impl PredictedStateMsg {
    fn from_state(tick: u64, state: &CharacterState, ground_net: u32) -> Self {
        let (ground_position, ground_rotation) = match &state.ground {
            Some(ground) => (ground.position.to_array(), ground.rotation.to_array()),
            None => ([0.0; 3], Quat::IDENTITY.to_array()),
        };
        Self {
            tick,
            translation: state.translation.to_array(),
            rotation: state.rotation.to_array(),
            vertical_velocity: state.vertical_velocity,
            grounded: state.grounded,
            ground_net,
            ground_position,
            ground_rotation,
        }
    }

    fn to_state(&self, ground: Option<CharacterGround>) -> CharacterState {
        CharacterState {
            translation: Vec3::from_array(self.translation),
            rotation: Quat::from_array(self.rotation),
            vertical_velocity: self.vertical_velocity,
            grounded: self.grounded,
            ground,
        }
    }
}

/// The local player entity on this (client) world.
pub struct LocalPlayer(pub Entity);

/// This tick's input, written by the game before `prediction_client_system` runs.
/// Consumed (taken) by the system; absence means idle input.
#[derive(Default)]
pub struct PendingInput(pub Option<CharacterInput>);

/// Client prediction bookkeeping.
pub struct PredictionClientState {
    buffer: PredictionBuffer<CharacterState, CharacterInput>,
    tick: u64,
    visual_offset: Vec3,
    last_acked: u64,
    /// Last predicted (pre-visual-offset) pose, so the next step's base state is
    /// never derived from the offset-shifted rendered transform.
    predicted: Option<(Vec3, Quat)>,
}

impl Default for PredictionClientState {
    fn default() -> Self {
        Self::new()
    }
}

impl PredictionClientState {
    /// Creates an empty prediction state (128-tick ring).
    pub fn new() -> Self {
        Self {
            buffer: PredictionBuffer::new(128),
            tick: 0,
            visual_offset: Vec3::ZERO,
            last_acked: 0,
            predicted: None,
        }
    }

    /// Unacknowledged predicted ticks.
    pub fn unacked(&self) -> usize {
        self.buffer.unacked()
    }
}

/// Server prediction bookkeeping: one authoritative player entity per client.
#[derive(Debug)]
pub struct PredictionServerState {
    /// Client -> player entity mapping, filled by the game.
    pub players: HashMap<ClientId, Entity>,
    /// Horizontal speed cap in m/s applied to client wishes (anti-cheat clamp).
    pub max_speed: f32,
    inputs: HashMap<ClientId, HashMap<u64, CharacterInput>>,
    last_input: HashMap<ClientId, CharacterInput>,
    last_processed: HashMap<ClientId, u64>,
    repeats: HashMap<ClientId, u32>,
}

impl Default for PredictionServerState {
    fn default() -> Self {
        Self {
            players: HashMap::new(),
            max_speed: 8.0,
            inputs: HashMap::new(),
            last_input: HashMap::new(),
            last_processed: HashMap::new(),
            repeats: HashMap::new(),
        }
    }
}

type Handles = (
    RigidBodyHandle,
    ColliderHandle,
    redox_physics::CharacterSettings,
    f32,
    f32,
);

fn player_handles(world: &World, entity: Entity) -> Option<Handles> {
    let body = world.get_component::<RigidBody>(entity)?.handle;
    let collider = world.get_component::<Collider>(entity)?.handle;
    let controller = world.get_component::<CharacterController>(entity)?;
    Some((
        body,
        collider,
        controller.settings,
        controller.gravity,
        controller.jump_speed,
    ))
}

fn apply_state(
    world: &mut World,
    physics: &mut PhysicsContext,
    entity: Entity,
    state: &CharacterState,
) {
    if let Some(transform) = world.get_component_mut::<Transform>(entity) {
        transform.translation = state.translation;
        transform.rotation = state.rotation;
    }
    if let Some(controller) = world.get_component_mut::<CharacterController>(entity) {
        controller.grounded = state.grounded;
        controller.desired_translation = Vec3::ZERO;
        controller.vertical_velocity = state.vertical_velocity;
        controller.ground_collider = state.ground.map(|ground| ground.collider);
        controller.ground_pose = state
            .ground
            .map(|ground| (ground.collider, ground.position));
        controller.ground_rotation = state.ground.map(|ground| ground.rotation);
    }
    if let Some(body) = world.get_component::<RigidBody>(entity) {
        physics.set_rigid_body_transform(body.handle, state.translation, state.rotation);
    }
}

fn states_match(a: &CharacterState, b: &CharacterState) -> bool {
    (a.translation - b.translation).length() <= 0.02
        && (a.vertical_velocity - b.vertical_velocity).abs() <= 0.05
        && a.grounded == b.grounded
}

fn ground_net_id(world: &World, ground: Option<CharacterGround>) -> u32 {
    let Some(ground) = ground else {
        return 0;
    };
    for (entity, collider) in world.query::<(Entity, &Collider)>().iter(world) {
        if collider.handle == ground.collider {
            return world
                .get_component::<NetId>(entity)
                .map_or(0, |net_id| net_id.0);
        }
    }
    0
}

fn ground_from_net(
    world: &World,
    client_state: &ReplicationClientState,
    msg: &PredictedStateMsg,
) -> Option<CharacterGround> {
    if msg.ground_net == 0 {
        return None;
    }
    let entity = client_state.by_net.get(&msg.ground_net).copied()?;
    let collider = world.get_component::<Collider>(entity)?.handle;
    Some(CharacterGround {
        collider,
        position: Vec3::from_array(msg.ground_position),
        rotation: Quat::from_array(msg.ground_rotation),
    })
}

/// Client per-tick step: reconcile acks, then predict this tick's input.
pub fn prediction_client_system<T: Transport + Send + Sync + 'static>(world: &mut World) {
    let Some(mut client) = world.remove_resource::<NetClient<T>>() else {
        return;
    };
    let local = world.get_resource::<LocalPlayer>().map(|player| player.0);
    let Some(local) = local else {
        world.insert_resource(client);
        return;
    };
    let Some((body, collider, settings, gravity, jump_speed)) = player_handles(world, local) else {
        world.insert_resource(client);
        return;
    };
    let Some(mut physics) = world.remove_resource::<PhysicsContext>() else {
        world.insert_resource(client);
        return;
    };
    let mut pending = world.remove_resource::<PendingInput>().unwrap_or_default();
    let mut state = world
        .remove_resource::<PredictionClientState>()
        .unwrap_or_default();

    // 1. Reconcile every authoritative answer that arrived.
    while client.peek_reliable_message_id() == Some(PREDICTED_STATE_MSG_ID) {
        let Some(bytes) = client.recv(Channel::Reliable) else {
            break;
        };
        let Ok(msg) = decode::<PredictedStateMsg>(&bytes) else {
            continue;
        };
        let ground = world
            .get_resource::<ReplicationClientState>()
            .and_then(|replication| ground_from_net(world, replication, &msg));
        let server_state = msg.to_state(ground);
        let displayed = world
            .get_component::<Transform>(local)
            .map_or(server_state.translation, |t| t.translation);
        if let Some(replay) = state
            .buffer
            .reconcile(msg.tick, &server_state, states_match)
        {
            let mut restored = server_state;
            for (tick, input) in replay {
                if let Some(next) = step_character(
                    &physics, body, collider, &settings, gravity, jump_speed, &restored, &input,
                    PREDICT_DT,
                ) {
                    restored = next;
                    state.buffer.push(tick, input, restored);
                }
            }
            apply_state(world, &mut physics, local, &restored);
            state.predicted = Some((restored.translation, restored.rotation));
            state.visual_offset = displayed - restored.translation;
        }
        state.last_acked = state.last_acked.max(msg.tick);
    }

    // 2. Predict this tick's input immediately (before any ack can arrive).
    let tick = state.tick + 1;
    let mut input = pending
        .0
        .take()
        .unwrap_or_else(|| CharacterInput::idle(tick));
    input.tick = tick;
    let current = world
        .get_component::<Transform>(local)
        .zip(world.get_component::<CharacterController>(local));
    if let Some((transform, controller)) = current {
        let mut base = CharacterState::from_controller(transform, controller);
        if let Some((translation, rotation)) = state.predicted {
            base.translation = translation;
            base.rotation = rotation;
        }
        if let Some(next) = step_character(
            &physics, body, collider, &settings, gravity, jump_speed, &base, &input, PREDICT_DT,
        ) {
            apply_state(world, &mut physics, local, &next);
            state.predicted = Some((next.translation, next.rotation));
            state.buffer.push(tick, input, next);
            state.tick = tick;
            let packet = InputPacket {
                tick,
                inputs: state
                    .buffer
                    .recent_inputs(3)
                    .into_iter()
                    .map(|(_, input)| CharacterInputWire::from(input))
                    .collect(),
            };
            if let Ok(bytes) = encode(&packet) {
                let _ = client.send(Channel::Unreliable, &bytes);
            }
        }
    }

    // 3. Decay the visual rollback offset onto the rendered transform.
    if state.visual_offset.length_squared() > 0.0 {
        state.visual_offset = smooth_correction(
            state.visual_offset,
            Vec3::ZERO,
            state.visual_offset.length(),
            PREDICT_DT,
        );
        if let Some(transform) = world.get_component_mut::<Transform>(local) {
            transform.translation += state.visual_offset;
        }
    }

    world.insert_resource(physics);
    world.insert_resource(state);
    world.insert_resource(client);
}

/// Server per-tick step: apply queued inputs authoritatively and answer each client
/// with the resulting state (reliable, one per processed tick).
pub fn prediction_server_system<T: Transport + Send + Sync + 'static>(world: &mut World) {
    let Some(mut server) = world.remove_resource::<NetServer<T>>() else {
        return;
    };
    let mut state = world
        .remove_resource::<PredictionServerState>()
        .unwrap_or_default();
    let mut physics_opt = world.remove_resource::<PhysicsContext>();
    let Some(physics) = physics_opt.as_mut() else {
        world.insert_resource(state);
        world.insert_resource(server);
        return;
    };

    // Drain input packets (peek first so game messages are never eaten).
    for client in server.client_ids() {
        while server.peek_unreliable_message_id(client) == Some(INPUT_PACKET_MSG_ID) {
            let Some(bytes) = server.recv(client, Channel::Unreliable) else {
                break;
            };
            let Ok(packet) = decode::<InputPacket>(&bytes) else {
                continue;
            };
            let last_processed = state.last_processed.get(&client).copied().unwrap_or(0);
            let tick_now = server.tick_number();
            for wire in packet.inputs {
                let input = CharacterInput::from(wire);
                if input.tick <= last_processed || input.tick > tick_now + 64 {
                    continue; // distant past (or far future) inputs are ignored
                }
                state
                    .inputs
                    .entry(client)
                    .or_default()
                    .insert(input.tick, input);
            }
        }
    }

    let due = server.take_due_ticks();
    let end_tick = server.tick_number();
    let first_tick = end_tick + 1 - u64::from(due);
    let players: Vec<(ClientId, Entity)> = state.players.iter().map(|(c, e)| (*c, *e)).collect();
    for offset in 0..due {
        let tick = first_tick + u64::from(offset);
        for (client, entity) in &players {
            let client = *client;
            let entity = *entity;
            let queued = state
                .inputs
                .get_mut(&client)
                .and_then(|queue| queue.remove(&tick));
            let input = match queued {
                Some(input) => {
                    state.repeats.insert(client, 0);
                    input
                }
                None => {
                    let repeats = state.repeats.entry(client).or_insert(0);
                    if *repeats < 3 {
                        *repeats += 1;
                        let mut repeated = state
                            .last_input
                            .get(&client)
                            .copied()
                            .unwrap_or_else(|| CharacterInput::idle(tick));
                        repeated.tick = tick;
                        repeated
                    } else {
                        CharacterInput::idle(tick)
                    }
                }
            };
            // Anti-cheat clamp: horizontal wish speed is capped on the server.
            let mut input = input;
            let cap = state.max_speed * PREDICT_DT;
            let horizontal = Vec3::new(input.wish.x, 0.0, input.wish.z);
            let len = horizontal.length();
            if len > cap && len > 0.0 {
                let scale = cap / len;
                input.wish.x *= scale;
                input.wish.z *= scale;
            }
            state.last_input.insert(client, input);
            state.last_processed.insert(client, tick);

            let Some((body, collider, settings, gravity, jump_speed)) =
                player_handles(world, entity)
            else {
                continue;
            };
            let (Some(transform), Some(controller)) = (
                world.get_component::<Transform>(entity),
                world.get_component::<CharacterController>(entity),
            ) else {
                continue;
            };
            let current = CharacterState::from_controller(transform, controller);
            let Some(next) = step_character(
                physics, body, collider, &settings, gravity, jump_speed, &current, &input,
                PREDICT_DT,
            ) else {
                continue;
            };
            apply_state(world, physics, entity, &next);
            let msg = PredictedStateMsg::from_state(tick, &next, ground_net_id(world, next.ground));
            if let Ok(bytes) = encode(&msg) {
                let _ = server.send(client, Channel::Reliable, &bytes);
            }
        }
    }

    world.insert_resource(physics_opt.take().expect("physics present"));
    world.insert_resource(state);
    world.insert_resource(server);
}
