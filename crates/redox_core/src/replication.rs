//! ECS replication glue (NET-02): server snapshots/deltas, client apply and remote
//! interpolation. Protocol types (bit codecs, snapshot delta format, lifecycle
//! messages) live in `redox_net::replicate`; this module owns the `World` side.
//!
//! Flow per server tick: assign `NetId`s to `Replicate` entities, collect quantized
//! component values, diff against each client's last *acknowledged delivered*
//! snapshot (clients AckTick every applied snapshot; the server tracks, per
//! client and tick, the state that delta actually put on that client's wire),
//! send the delta on the snapshot channel within a byte budget (oldest-sent
//! first, the rest next tick), and mirror spawn/despawn lifecycle per client on
//! the reliable channel (late joiners get a bootstrap spawn for every existing
//! entity). Clients apply deltas, keep an 8-sample interpolation buffer per
//! remote entity and render 3 ticks behind the server tick estimate.

use std::any::Any;
use std::collections::{HashMap, HashSet, VecDeque};

use redox_ecs::{Component, Entity, World};
use redox_math::Transform;
use redox_net::replicate::{
    ACK_TICK_MSG_ID, AckTickMsg, DESPAWN_MSG_ID, DespawnMsg, SPAWN_MSG_ID, SnapshotDelta, SpawnMsg,
    decode_snapshot_delta, encode_snapshot_delta,
};
use redox_net::{
    Channel, ClientId, NetClient, NetId, NetServer, Replicated, ReplicationRegistry, Transport,
    decode, encode,
};

/// Marker: this entity's replicated components are owned by the server.
#[derive(Debug)]
pub struct Replicate;

/// Marker: this entity is a client-side replica and is not simulated locally.
#[derive(Debug)]
pub struct Remote;

/// Ticks behind the server-tick estimate that remote entities are rendered at.
pub const INTERP_DELAY_TICKS: u64 = 3;
/// Sample jumps beyond this distance snap instead of interpolating across the map.
pub const TELEPORT_DISTANCE: f32 = 10.0;
/// Extrapolation horizon past the newest sample (0.25 s at the 30 Hz server tick).
pub const MAX_EXTRAPOLATION_TICKS: u64 = 8;
/// Per-tick snapshot budget in encoded bytes; overflow ages into the next tick.
const SNAPSHOT_BUDGET_BYTES: usize = 8192;
/// Per-client delivered-state history kept for ack matching (ticks).
const HISTORY_TICKS: usize = 256;
/// Interpolation samples kept per remote entity.
const BUFFER_SAMPLES: usize = 8;

type BoxedValue = Box<dyn Any + Send + Sync>;
type Getter = fn(&World, Entity) -> Option<BoxedValue>;
type Setter = fn(&mut World, Entity, &(dyn Any + Send + Sync));

/// Typed component codecs bridging the byte registry and the ECS world.
#[derive(Default)]
pub struct ReplicationTypes {
    codecs: ReplicationRegistry,
    getters: HashMap<u16, Getter>,
    setters: HashMap<u16, Setter>,
}

impl ReplicationTypes {
    /// A registry with `Transform` pre-registered (the v1 replicated component).
    pub fn new() -> Self {
        let mut types = Self::default();
        types
            .register::<Transform>()
            .expect("Transform registers on a fresh registry");
        types
    }

    /// Registers a component type for replication on both peers.
    ///
    /// # Errors
    ///
    /// Returns the duplicate-registration error from the codec registry.
    pub fn register<T>(&mut self) -> Result<(), redox_net::DecodeError>
    where
        T: Replicated + Component + Clone,
    {
        self.codecs.register::<T>()?;
        self.getters.insert(T::TYPE_ID, |world, entity| {
            world
                .get_component::<T>(entity)
                .map(|c| Box::new(c.clone()) as BoxedValue)
        });
        self.setters.insert(T::TYPE_ID, |world, entity, value| {
            if let Some(typed) = value.downcast_ref::<T>() {
                world.add_component(entity, typed.clone());
            }
        });
        Ok(())
    }

    /// The byte-oriented codec registry.
    pub fn codecs(&self) -> &ReplicationRegistry {
        &self.codecs
    }

    fn get(&self, world: &World, type_id: u16, entity: Entity) -> Option<BoxedValue> {
        (self.getters.get(&type_id)?)(world, entity)
    }

    fn set(
        &self,
        world: &mut World,
        type_id: u16,
        entity: Entity,
        value: &(dyn Any + Send + Sync),
    ) {
        if let Some(setter) = self.setters.get(&type_id) {
            setter(world, entity, value);
        }
    }
}

/// Server-side replication state.
#[derive(Default)]
pub struct ReplicationServerState {
    next_id: u32,
    /// Net ids each client has been sent a `Spawn` for (NET-2: per-client, so a
    /// late joiner bootstraps every existing entity instead of none).
    known: HashMap<ClientId, HashSet<u32>>,
    baselines: HashMap<ClientId, HashMap<u32, HashMap<u16, Vec<u8>>>>,
    /// Per client, per tick: the entity state that tick's delta actually
    /// delivered to that client (NET-3). An ack selects this state, never the
    /// full server snapshot of that tick.
    sent: HashMap<ClientId, HashMap<u64, HashMap<u32, HashMap<u16, Vec<u8>>>>>,
    last_sent: HashMap<u32, u64>,
}

impl ReplicationServerState {
    fn baseline_for(&mut self, client: ClientId) -> HashMap<u32, HashMap<u16, Vec<u8>>> {
        self.baselines.entry(client).or_default().clone()
    }
}

/// Client-side replication state.
#[derive(Default)]
pub struct ReplicationClientState {
    pub(crate) by_net: HashMap<u32, Entity>,
    buffers: HashMap<u32, VecDeque<(u64, Transform)>>,
    last_acked: u64,
}

/// Server: assign ids, collect values, send lifecycle + per-client deltas each due tick.
pub fn replication_send_system<T: Transport + Send + Sync + 'static>(world: &mut World) {
    let Some(mut server) = world.remove_resource::<NetServer<T>>() else {
        return;
    };
    let types = match world.remove_resource::<ReplicationTypes>() {
        Some(types) => types,
        None => {
            world.insert_resource(server);
            return;
        }
    };
    let mut state = world
        .remove_resource::<ReplicationServerState>()
        .unwrap_or_default();

    // Acknowledgements first: they select each client's delta baseline.
    for client in server.client_ids() {
        while server.peek_reliable_message_id(client) == Some(ACK_TICK_MSG_ID) {
            let Some(bytes) = server.recv(client, Channel::Reliable) else {
                break;
            };
            if let Ok(ack) = decode::<AckTickMsg>(&bytes) {
                // Baseline = what that tick's delta actually delivered to this
                // client. Unknown tick (evicted/never sent): empty baseline
                // forces a full-state delta next round instead of pretending
                // the client holds the full server snapshot.
                let baseline = state
                    .sent
                    .get(&client)
                    .and_then(|per_tick| per_tick.get(&ack.tick))
                    .cloned()
                    .unwrap_or_default();
                state.baselines.insert(client, baseline);
            }
        }
    }

    let due = server.take_due_ticks();
    if due > 0 {
        let tick = server.tick_number();
        // Assign ids to `Replicate` entities that lack one.
        let replicated: Vec<Entity> = world
            .query::<(Entity, &Replicate)>()
            .iter(world)
            .map(|(entity, _)| entity)
            .collect();
        let mut assignments: Vec<(Entity, u32)> = Vec::new();
        let mut next_id = state.next_id;
        for entity in &replicated {
            match world.get_component::<NetId>(*entity) {
                Some(net_id) => assignments.push((*entity, net_id.0)),
                None => {
                    assignments.push((*entity, next_id));
                    next_id = next_id.wrapping_add(1);
                }
            }
        }
        state.next_id = next_id;
        for (entity, net_id) in &assignments {
            if world.get_component::<NetId>(*entity).is_none() {
                world.add_component(*entity, NetId(*net_id));
            }
        }

        // Current quantized values per net id.
        let mut current: HashMap<u32, HashMap<u16, Vec<u8>>> = HashMap::new();
        for (entity, net_id) in &assignments {
            let mut values = HashMap::new();
            for type_id in types.codecs.type_ids() {
                if let Some(value) = types.get(world, type_id, *entity)
                    && let Ok(bytes) = types.codecs.encode_component(type_id, value.as_ref())
                {
                    values.insert(type_id, bytes);
                }
            }
            current.insert(*net_id, values);
        }

        // Lifecycle on the reliable channel (a lost snapshot despawn would ghost forever).
        // Per client: a late joiner receives a `Spawn` bootstrap for every net
        // id that already exists (NET-2), and despawns go only to clients that
        // actually knew the entity.
        let current_nets: HashSet<u32> = current.keys().copied().collect();
        let client_ids = server.client_ids();
        state.known.retain(|c, _| client_ids.contains(c));
        state.sent.retain(|c, _| client_ids.contains(c));
        state.baselines.retain(|c, _| client_ids.contains(c));
        for client in &client_ids {
            let known_c = state.known.entry(*client).or_default();
            for net_id in &current_nets {
                if !known_c.contains(net_id) {
                    let components: Vec<(u16, Vec<u8>)> = current[net_id]
                        .iter()
                        .map(|(type_id, bytes)| (*type_id, bytes.clone()))
                        .collect();
                    if let Ok(bytes) = encode(&SpawnMsg {
                        net_id: *net_id,
                        components,
                    }) {
                        let _ = server.send(*client, Channel::Reliable, &bytes);
                    }
                }
            }
            let gone: Vec<u32> = known_c.difference(&current_nets).copied().collect();
            for net_id in gone {
                if let Ok(bytes) = encode(&DespawnMsg { net_id }) {
                    let _ = server.send(*client, Channel::Reliable, &bytes);
                }
            }
            *known_c = current_nets.clone();
        }
        state
            .last_sent
            .retain(|net_id, _| current_nets.contains(net_id));

        // Per-client deltas against the acked baseline, oldest-sent first within budget.
        for client in server.client_ids() {
            let baseline = state.baseline_for(client);
            let mut changes: Vec<(NetId, u16, Vec<u8>)> = Vec::new();
            for (net_id, values) in &current {
                for (type_id, bytes) in values {
                    let unchanged = baseline
                        .get(net_id)
                        .and_then(|known| known.get(type_id))
                        .is_some_and(|known| known == bytes);
                    if !unchanged {
                        changes.push((NetId(*net_id), *type_id, bytes.clone()));
                    }
                }
            }
            changes.sort_by_key(|(net_id, _, _)| {
                (
                    state.last_sent.get(&net_id.0).copied().unwrap_or(0),
                    net_id.0,
                )
            });
            let mut chosen: Vec<(NetId, u16, Vec<u8>)> = Vec::new();
            let mut spent = 12usize;
            for change in changes {
                let cost = 10 + change.2.len();
                if spent + cost > SNAPSHOT_BUDGET_BYTES && !chosen.is_empty() {
                    break;
                }
                spent += cost;
                chosen.push(change);
            }
            let sent_nets: Vec<u32> = chosen.iter().map(|(net_id, _, _)| net_id.0).collect();
            if !chosen.is_empty() {
                // Record the state this delta puts on the client's wire, so a
                // later ack advances the baseline only by what was delivered
                // (NET-3), not by the full snapshot of that tick.
                let mut applied = baseline.clone();
                for (net_id, type_id, bytes) in &chosen {
                    applied
                        .entry(net_id.0)
                        .or_default()
                        .insert(*type_id, bytes.clone());
                }
                let per_tick = state.sent.entry(client).or_default();
                per_tick.insert(tick, applied);
                while per_tick.len() > HISTORY_TICKS {
                    let oldest = *per_tick.keys().min().expect("non-empty while pruning");
                    per_tick.remove(&oldest);
                }
                let delta = SnapshotDelta {
                    tick,
                    changes: chosen,
                };
                let bytes = encode_snapshot_delta(&delta);
                let _ = server.send(client, Channel::Snapshots, &bytes);
            }
            for net_id in sent_nets {
                state.last_sent.insert(net_id, tick);
            }
        }
    }

    world.insert_resource(types);
    world.insert_resource(state);
    world.insert_resource(server);
}

/// Client: apply lifecycle events and snapshot deltas, ack the applied tick.
pub fn replication_receive_system<T: Transport + Send + Sync + 'static>(world: &mut World) {
    let Some(mut client) = world.remove_resource::<NetClient<T>>() else {
        return;
    };
    let types = match world.remove_resource::<ReplicationTypes>() {
        Some(types) => types,
        None => {
            world.insert_resource(client);
            return;
        }
    };
    let mut state = world
        .remove_resource::<ReplicationClientState>()
        .unwrap_or_default();

    loop {
        match client.peek_reliable_message_id() {
            Some(SPAWN_MSG_ID) => {
                let Some(bytes) = client.recv(Channel::Reliable) else {
                    break;
                };
                let Ok(msg) = decode::<SpawnMsg>(&bytes) else {
                    continue;
                };
                let entity = match state.by_net.get(&msg.net_id) {
                    Some(&entity) => entity,
                    None => {
                        let entity = world.spawn();
                        world.add_component(entity, NetId(msg.net_id));
                        world.add_component(entity, Remote);
                        state.by_net.insert(msg.net_id, entity);
                        entity
                    }
                };
                apply_components(
                    world,
                    &types,
                    &mut state,
                    entity,
                    msg.net_id,
                    &msg.components,
                    0,
                );
            }
            Some(DESPAWN_MSG_ID) => {
                let Some(bytes) = client.recv(Channel::Reliable) else {
                    break;
                };
                let Ok(msg) = decode::<DespawnMsg>(&bytes) else {
                    continue;
                };
                if let Some(entity) = state.by_net.remove(&msg.net_id) {
                    world.despawn(entity);
                    state.buffers.remove(&msg.net_id);
                }
            }
            _ => break,
        }
    }

    let mut last_applied: Option<u64> = None;
    while let Some((tick, payload)) = client.recv_snapshot() {
        match decode_snapshot_delta(&payload) {
            Ok(delta) => {
                // Reliable lifecycle messages can arrive after this snapshot.
                // Keep the old baseline so the server retries the missed state.
                if delta
                    .changes
                    .iter()
                    .any(|(net_id, _, _)| !state.by_net.contains_key(&net_id.0))
                {
                    continue;
                }
                for (net_id, type_id, bytes) in &delta.changes {
                    let entity = state.by_net[&net_id.0];
                    apply_components(
                        world,
                        &types,
                        &mut state,
                        entity,
                        net_id.0,
                        &[(*type_id, bytes.clone())],
                        delta.tick,
                    );
                }
                last_applied = Some(last_applied.map_or(delta.tick, |prev| prev.max(delta.tick)));
            }
            Err(error) => log::warn!("replication: bad snapshot delta: {error}"),
        }
        let _ = tick;
    }
    if let Some(tick) = last_applied
        && tick != state.last_acked
    {
        state.last_acked = tick;
        if let Ok(bytes) = encode(&AckTickMsg { tick }) {
            let _ = client.send(Channel::Reliable, &bytes);
        }
    }

    world.insert_resource(types);
    world.insert_resource(state);
    world.insert_resource(client);
}

/// Applies decoded components to one entity; Transform values also feed the
/// interpolation buffer (only snapshot changes carry a tick — spawn uses tick 0
/// and is overwritten by the first real snapshot).
#[allow(clippy::too_many_arguments)]
fn apply_components(
    world: &mut World,
    types: &ReplicationTypes,
    state: &mut ReplicationClientState,
    entity: Entity,
    net_id: u32,
    components: &[(u16, Vec<u8>)],
    tick: u64,
) {
    for (type_id, bytes) in components {
        let Ok(value) = types.codecs.decode_component(*type_id, bytes) else {
            log::warn!("replication: undecodable component type {type_id} for net {net_id}");
            continue;
        };
        types.set(world, *type_id, entity, value.as_ref());
        if *type_id == Transform::TYPE_ID
            && let Some(transform) = value.downcast_ref::<Transform>()
        {
            let buffer = state.buffers.entry(net_id).or_default();
            buffer.push_back((tick, *transform));
            while buffer.len() > BUFFER_SAMPLES {
                buffer.pop_front();
            }
        }
    }
}

/// Client: renders remote entities at `server_tick_estimate - INTERP_DELAY_TICKS`.
pub fn replication_interp_system<T: Transport + Send + Sync + 'static>(world: &mut World) {
    let render_tick = match world.get_resource::<NetClient<T>>() {
        Some(client) => match client.server_tick_estimate() {
            Some(estimate) => estimate.saturating_sub(INTERP_DELAY_TICKS),
            None => return,
        },
        None => return,
    };
    let Some(state) = world.get_resource::<ReplicationClientState>() else {
        return;
    };
    let mut updates: Vec<(Entity, Transform)> = Vec::new();
    for (net_id, buffer) in &state.buffers {
        let Some(&entity) = state.by_net.get(net_id) else {
            continue;
        };
        if let Some(transform) = sample_buffer(buffer, render_tick) {
            updates.push((entity, transform));
        }
    }
    for (entity, transform) in updates {
        world.add_component(entity, transform);
    }
}

/// Interpolates (or briefly extrapolates) one sample buffer at `tick`.
fn sample_buffer(buffer: &VecDeque<(u64, Transform)>, tick: u64) -> Option<Transform> {
    let first = buffer.front()?;
    let last = buffer.back()?;
    if tick <= first.0 {
        return Some(first.1);
    }
    if tick >= last.0 {
        // Extrapolate by the last segment's velocity for at most the horizon, then hold.
        if buffer.len() >= 2 && tick - last.0 <= MAX_EXTRAPOLATION_TICKS {
            let prev = &buffer[buffer.len() - 2];
            let dt = (last.0 - prev.0) as f32;
            if dt > 0.0 {
                let over = (tick - last.0) as f32;
                let velocity = (last.1.translation - prev.1.translation) / dt;
                return Some(Transform {
                    translation: last.1.translation + velocity * over,
                    ..last.1
                });
            }
        }
        return Some(last.1);
    }
    for i in 0..buffer.len().saturating_sub(1) {
        let (a_tick, a) = &buffer[i];
        let (b_tick, b) = &buffer[i + 1];
        if tick >= *a_tick && tick <= *b_tick {
            if b_tick == a_tick {
                return Some(*b);
            }
            if (b.translation - a.translation).length() > TELEPORT_DISTANCE {
                return Some(*b);
            }
            let t = (tick - a_tick) as f32 / (b_tick - a_tick) as f32;
            return Some(<Transform as Replicated>::interpolate(a, b, t));
        }
    }
    Some(last.1)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn transform(x: f32) -> Transform {
        Transform {
            translation: redox_math::Vec3::new(x, 0.0, 0.0),
            rotation: redox_math::Quat::IDENTITY,
            scale: redox_math::Vec3::ONE,
        }
    }

    #[test]
    fn interpolation_is_exact_between_snapshots_with_constant_velocity() {
        let buffer: VecDeque<(u64, Transform)> = [(0, transform(0.0)), (10, transform(10.0))]
            .into_iter()
            .collect();
        let got = sample_buffer(&buffer, 5).unwrap();
        assert!(
            (got.translation.x - 5.0).abs() < 1e-3,
            "x = {}",
            got.translation.x
        );
    }

    #[test]
    fn extrapolation_stops_after_the_limit() {
        let buffer: VecDeque<(u64, Transform)> = [(0, transform(0.0)), (10, transform(10.0))]
            .into_iter()
            .collect();
        let near = sample_buffer(&buffer, 12).unwrap();
        assert!(
            (near.translation.x - 12.0).abs() < 1e-3,
            "x = {}",
            near.translation.x
        );
        let far = sample_buffer(&buffer, 10 + MAX_EXTRAPOLATION_TICKS + 5).unwrap();
        assert!(
            (far.translation.x - 10.0).abs() < 1e-3,
            "held at {}",
            far.translation.x
        );
    }

    #[test]
    fn a_teleport_does_not_slide_across_the_map() {
        let buffer: VecDeque<(u64, Transform)> = [(0, transform(0.0)), (10, transform(500.0))]
            .into_iter()
            .collect();
        let got = sample_buffer(&buffer, 5).unwrap();
        assert!(
            (got.translation.x - 500.0).abs() < 1e-3,
            "snapped: {}",
            got.translation.x
        );
    }
}
