//! ECS replication over the deterministic loopback wire (NET-02 acceptance):
//! two clients track a server-owned moving entity within one snapshot tick,
//! converge after heavy snapshot loss, and despawns never ghost.

#![allow(clippy::unwrap_used)]

use std::time::Duration;

use redox_core::{
    Remote, Replicate, ReplicationClientState, ReplicationServerState, ReplicationTypes,
    replication_receive_system, replication_send_system,
};
use redox_ecs::World;
use redox_math::{Transform, Vec3};
use redox_net::{
    ClientId, LoopbackConditions, LoopbackTransport, LoopbackWire, NetClient, NetId, NetServer,
};

const TICK: Duration = Duration::from_millis(33);

fn transform(x: f32) -> Transform {
    Transform {
        translation: Vec3::new(x, 0.0, 0.0),
        rotation: redox_math::Quat::IDENTITY,
        scale: Vec3::ONE,
    }
}

struct Harness {
    server_world: World,
    entity: redox_ecs::Entity,
    clients: Vec<(World, u32)>,
}

fn harness(conditions: LoopbackConditions, client_count: u32) -> Harness {
    let wire = LoopbackWire::new(conditions);
    let mut server_world = World::new();
    server_world.insert_resource(NetServer::new(wire.server()));
    server_world.insert_resource(ReplicationTypes::new());
    server_world.insert_resource(ReplicationServerState::default());
    let entity = server_world.spawn();
    server_world.add_component(entity, Replicate);
    server_world.add_component(entity, transform(0.0));

    let mut clients = Vec::new();
    for id in 1..=client_count {
        let mut world = World::new();
        world.insert_resource(NetClient::new(wire.client(ClientId(id))));
        world.insert_resource(ReplicationTypes::new());
        world.insert_resource(ReplicationClientState::default());
        clients.push((world, id));
    }
    // One poll round so the clients connect before the first snapshot tick.
    step(&mut server_world, &mut clients);
    Harness {
        server_world,
        entity,
        clients,
    }
}

fn step(server_world: &mut World, clients: &mut [(World, u32)]) {
    if let Some(server) = server_world.get_resource_mut::<NetServer<LoopbackTransport>>() {
        server.poll(TICK);
    }
    replication_send_system::<LoopbackTransport>(server_world);
    for (world, _) in clients.iter_mut() {
        if let Some(client) = world.get_resource_mut::<NetClient<LoopbackTransport>>() {
            client.poll(TICK);
        }
        replication_receive_system::<LoopbackTransport>(world);
    }
}

fn remote_x(world: &World) -> Option<f32> {
    world
        .query::<(redox_ecs::Entity, &Remote, &Transform)>()
        .iter(world)
        .map(|(_, _, transform)| transform.translation.x)
        .next()
}

#[test]
fn two_clients_see_the_third_entity_move_within_one_snapshot_tick() {
    let mut h = harness(LoopbackConditions::default(), 2);
    let mut server_x = 0.0f32;
    for _ in 0..60 {
        server_x += 0.1;
        h.server_world.add_component(h.entity, transform(server_x));
        step(&mut h.server_world, &mut h.clients);
    }
    for (world, id) in &h.clients {
        let x = remote_x(world).unwrap_or_else(|| panic!("client {id} has no remote entity"));
        assert!(
            (server_x - x).abs() <= 0.11,
            "client {id} at x={x}, server at {server_x} (delay must be <= 1 tick)"
        );
    }
}

#[test]
fn a_lost_snapshot_is_covered_by_the_next_delta_from_the_last_ack() {
    let conditions = LoopbackConditions {
        latency: Duration::from_millis(10),
        jitter: Duration::from_millis(5),
        loss: 0.5,
        duplicate: 0.0,
        seed: 11,
    };
    let mut h = harness(conditions, 1);
    let mut server_x = 0.0f32;
    for _ in 0..30 {
        server_x += 0.2;
        h.server_world.add_component(h.entity, transform(server_x));
        step(&mut h.server_world, &mut h.clients);
    }
    // Motion stops; deltas from the last ack must still converge the client.
    for _ in 0..300 {
        step(&mut h.server_world, &mut h.clients);
    }
    let x = remote_x(&h.clients[0].0).expect("remote entity exists");
    assert!(
        (server_x - x).abs() < 0.01,
        "client converged to {x}, server at {server_x}"
    );
}

#[test]
fn a_despawn_reaches_the_client_even_if_snapshots_are_lost() {
    let conditions = LoopbackConditions {
        latency: Duration::from_millis(10),
        jitter: Duration::from_millis(5),
        loss: 0.5,
        duplicate: 0.0,
        seed: 5,
    };
    let mut h = harness(conditions, 1);
    for tick in 0..20 {
        h.server_world
            .add_component(h.entity, transform(tick as f32 * 0.1));
        step(&mut h.server_world, &mut h.clients);
    }
    assert!(
        remote_x(&h.clients[0].0).is_some(),
        "entity replicated before despawn"
    );

    h.server_world.despawn(h.entity);
    for _ in 0..120 {
        step(&mut h.server_world, &mut h.clients);
    }
    assert!(
        remote_x(&h.clients[0].0).is_none(),
        "despawn must not ghost on the client"
    );
}

fn remote_xs(world: &World) -> std::collections::HashMap<u32, f32> {
    world
        .query::<(&NetId, &Remote, &Transform)>()
        .iter(world)
        .map(|(net_id, _, transform)| (net_id.0, transform.translation.x))
        .collect()
}

#[test]
fn late_joining_client_receives_existing_entities() {
    let wire = LoopbackWire::new(LoopbackConditions::default());
    let mut server_world = World::new();
    server_world.insert_resource(NetServer::new(wire.server()));
    server_world.insert_resource(ReplicationTypes::new());
    server_world.insert_resource(ReplicationServerState::default());
    let entity = server_world.spawn();
    server_world.add_component(entity, Replicate);
    server_world.add_component(entity, transform(3.0));

    // Server ticks run before any client exists.
    for _ in 0..5 {
        if let Some(server) = server_world.get_resource_mut::<NetServer<LoopbackTransport>>() {
            server.poll(TICK);
        }
        replication_send_system::<LoopbackTransport>(&mut server_world);
    }

    let mut client_world = World::new();
    client_world.insert_resource(NetClient::new(wire.client(ClientId(1))));
    client_world.insert_resource(ReplicationTypes::new());
    client_world.insert_resource(ReplicationClientState::default());

    let mut last_x = 3.0f32;
    for i in 1..=30u32 {
        last_x = 3.0 + i as f32 * 0.1;
        server_world.add_component(entity, transform(last_x));
        if let Some(server) = server_world.get_resource_mut::<NetServer<LoopbackTransport>>() {
            server.poll(TICK);
        }
        replication_send_system::<LoopbackTransport>(&mut server_world);
        if let Some(client) = client_world.get_resource_mut::<NetClient<LoopbackTransport>>() {
            client.poll(TICK);
        }
        replication_receive_system::<LoopbackTransport>(&mut client_world);
    }
    let x = remote_x(&client_world).expect("late joiner must receive a bootstrap replica");
    assert!(
        (x - last_x).abs() <= 0.11,
        "late joiner at x={x}, server at {last_x}"
    );
}

#[test]
fn many_entities_converge_despite_snapshot_budget() {
    let wire = LoopbackWire::new(LoopbackConditions::default());
    let mut server_world = World::new();
    server_world.insert_resource(NetServer::new(wire.server()));
    server_world.insert_resource(ReplicationTypes::new());
    server_world.insert_resource(ReplicationServerState::default());
    let mut entities = Vec::new();
    for i in 0..200u32 {
        let entity = server_world.spawn();
        server_world.add_component(entity, Replicate);
        server_world.add_component(entity, transform(i as f32));
        entities.push(entity);
    }
    let mut client_world = World::new();
    client_world.insert_resource(NetClient::new(wire.client(ClientId(1))));
    client_world.insert_resource(ReplicationTypes::new());
    client_world.insert_resource(ReplicationClientState::default());
    let mut clients = vec![(client_world, 1u32)];

    // Every entity changes every tick: one snapshot delta cannot carry them
    // all within the byte budget, so acks must only advance the baseline by
    // what was actually delivered or the rest would never be resent.
    for tick in 1..=10u32 {
        for (i, entity) in entities.iter().enumerate() {
            server_world.add_component(*entity, transform(i as f32 + tick as f32));
        }
        step(&mut server_world, &mut clients);
    }
    for _ in 0..300 {
        step(&mut server_world, &mut clients);
    }

    let server_xs: std::collections::HashMap<u32, f32> = server_world
        .query::<(&NetId, &Transform)>()
        .iter(&server_world)
        .map(|(net_id, transform)| (net_id.0, transform.translation.x))
        .collect();
    let client_xs = remote_xs(&clients[0].0);
    assert_eq!(client_xs.len(), 200, "every entity must replicate");
    for (net_id, server_x) in &server_xs {
        let client_x = client_xs[net_id];
        assert!(
            (client_x - server_x).abs() < 0.01,
            "net {net_id}: client at {client_x}, server at {server_x}"
        );
    }
}

#[test]
fn snapshot_before_spawn_is_not_acked_and_retry_is_applied() {
    use redox_net::{
        AckTickMsg, Channel, Replicated, ReplicationRegistry, SnapshotDelta, SpawnMsg, decode,
        encode, encode_snapshot_delta,
    };

    let wire = LoopbackWire::new(LoopbackConditions::default());
    let id = ClientId(1);
    let mut server = NetServer::new(wire.server());
    let mut client_world = World::new();
    client_world.insert_resource(NetClient::new(wire.client(id)));
    client_world.insert_resource(ReplicationTypes::new());

    let mut exchange = |server: &mut NetServer<LoopbackTransport>| {
        for _ in 0..4 {
            server.poll(TICK);
            client_world
                .get_resource_mut::<NetClient<LoopbackTransport>>()
                .unwrap()
                .poll(TICK);
            replication_receive_system::<LoopbackTransport>(&mut client_world);
        }
        remote_x(&client_world)
    };
    exchange(&mut server);

    let mut codecs = ReplicationRegistry::new();
    codecs.register::<Transform>().unwrap();
    let component = |x| {
        codecs
            .encode_component(Transform::TYPE_ID, &transform(x))
            .unwrap()
    };
    let snapshot = |tick| {
        encode_snapshot_delta(&SnapshotDelta {
            tick,
            changes: vec![(NetId(7), Transform::TYPE_ID, component(2.0))],
        })
    };

    server.send(id, Channel::Snapshots, &snapshot(10)).unwrap();
    assert_eq!(exchange(&mut server), None);
    assert!(server.recv(id, Channel::Reliable).is_none());

    let spawn = encode(&SpawnMsg {
        net_id: 7,
        components: vec![(Transform::TYPE_ID, component(1.0))],
    })
    .unwrap();
    server.send(id, Channel::Reliable, &spawn).unwrap();
    assert!((exchange(&mut server).unwrap() - 1.0).abs() < 0.01);

    server.send(id, Channel::Snapshots, &snapshot(11)).unwrap();
    assert!((exchange(&mut server).unwrap() - 2.0).abs() < 0.01);
    let ack = server.recv(id, Channel::Reliable).unwrap();
    assert_eq!(decode::<AckTickMsg>(&ack).unwrap().tick, 11);
}
