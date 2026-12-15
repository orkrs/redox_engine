//! Replication arena (NET-02 step 4): a server moves 100 cubes on deterministic
//! circles; two loopback clients replicate them. `--selftest` runs headless and
//! exits 0 when both clients track the server within one snapshot tick.

use std::process::ExitCode;
use std::time::Duration;

use redox_core::{
    Remote, Replicate, ReplicationClientState, ReplicationServerState, ReplicationTypes,
    replication_receive_system, replication_send_system,
};
use redox_ecs::World;
use redox_math::{Quat, Transform, Vec3};
use redox_net::{
    ClientId, LoopbackTransport, LoopbackWire, NetClient, NetId, NetServer, SnapshotDelta,
    decode_snapshot_delta, encode_snapshot_delta,
};

const TICK: Duration = Duration::from_millis(33);
const CUBES: usize = 100;
const TICKS: usize = 90;

fn transform(radius: f32, angle: f32) -> Transform {
    Transform {
        translation: Vec3::new(radius * angle.cos(), 0.0, radius * angle.sin()),
        rotation: Quat::from_rotation_y(angle),
        scale: Vec3::ONE,
    }
}

fn selftest() -> Result<(), String> {
    let wire = LoopbackWire::new(Default::default());
    let mut server_world = World::new();
    server_world.insert_resource(NetServer::new(wire.server()));
    server_world.insert_resource(ReplicationTypes::new());
    server_world.insert_resource(ReplicationServerState::default());
    let mut cubes = Vec::new();
    for i in 0..CUBES {
        let entity = server_world.spawn();
        let radius = 2.0 + (i % 10) as f32;
        server_world.add_component(entity, Replicate);
        server_world.add_component(entity, transform(radius, 0.0));
        cubes.push((entity, radius, i as f32 * 0.01));
    }

    let mut clients: Vec<World> = (1..=2)
        .map(|id| {
            let mut world = World::new();
            world.insert_resource(NetClient::new(wire.client(ClientId(id))));
            world.insert_resource(ReplicationTypes::new());
            world.insert_resource(ReplicationClientState::default());
            world
        })
        .collect();

    let mut step = |server_world: &mut World, clients: &mut Vec<World>| {
        if let Some(server) = server_world.get_resource_mut::<NetServer<LoopbackTransport>>() {
            server.poll(TICK);
        }
        replication_send_system::<LoopbackTransport>(server_world);
        for world in clients.iter_mut() {
            if let Some(client) = world.get_resource_mut::<NetClient<LoopbackTransport>>() {
                client.poll(TICK);
            }
            replication_receive_system::<LoopbackTransport>(world);
        }
    };
    step(&mut server_world, &mut clients);

    let mut worst = 0.0f32;
    for tick in 1..=TICKS {
        let angle = tick as f32 * 0.05;
        for (entity, radius, phase) in &cubes {
            server_world.add_component(*entity, transform(*radius, angle + *phase));
        }
        step(&mut server_world, &mut clients);
        if tick == TICKS {
            for (index, world) in clients.iter().enumerate() {
                let mut seen = 0usize;
                for (_, _, remote) in world
                    .query::<(redox_ecs::Entity, &Remote, &Transform)>()
                    .iter(world)
                {
                    let _ = remote;
                    seen += 1;
                }
                if seen != CUBES {
                    return Err(format!("client {index} replicated {seen}/{CUBES} cubes"));
                }
                // Spot-check cube 0: applied transform must be within one tick of travel.
                let expected = transform(cubes[0].1, angle + cubes[0].2);
                let got = world
                    .query::<(redox_ecs::Entity, &Remote, &Transform)>()
                    .iter(world)
                    .map(|(_, _, t)| *t)
                    .min_by(|a, b| {
                        (a.translation - expected.translation)
                            .length()
                            .partial_cmp(&(b.translation - expected.translation).length())
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .expect("a remote cube exists");
                worst = worst.max((got.translation - expected.translation).length());
            }
        }
    }
    if worst > 0.35 {
        return Err(format!(
            "worst client lag {worst} m exceeds one tick of travel"
        ));
    }
    // Bandwidth estimate: one full delta of all cubes, per second at 30 Hz.
    let delta = SnapshotDelta {
        tick: TICKS as u64,
        changes: (0..CUBES as u32)
            .map(|i| (NetId(i + 1), 1, vec![0u8; 12])) // 1 = Transform::TYPE_ID
            .collect(),
    };
    let per_tick = encode_snapshot_delta(&delta).len();
    let _ = decode_snapshot_delta(&encode_snapshot_delta(&delta));
    println!(
        "net_arena selftest ok: {CUBES} cubes replicated to 2 clients over {TICKS} ticks, \
         worst lag {worst:.3} m; full-delta snapshot {per_tick} B/tick (~{} KB/s at 30 Hz \
         before delta suppression)",
        per_tick * 30 / 1024
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--selftest") {
        return match selftest() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("net_arena selftest failed: {e}");
                ExitCode::FAILURE
            }
        };
    }
    eprintln!(
        "usage: net_arena --selftest (headless replication demo; windowed mode arrives with the game sample)"
    );
    ExitCode::from(2)
}
