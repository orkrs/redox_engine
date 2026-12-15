//! Navigation avoidance micro-benchmarks: `cargo bench -p redox_nav`.
//!
//! Scenes: an open 30x12 m floor, agents starting on a grid and walking to one goal.
//! `throttled_call` is the amortised cost per 60 Hz frame call with the default 20 Hz
//! avoidance throttle; `due_tick` disables throttling, so every call is a backend tick
//! (the peak cost a throttled frame can hit); `no_goal` is the sleeping case.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use redox_math::Vec3;
use redox_nav::{
    AgentParams, AvoidanceParams, AvoidanceSettings, NavAgentId, NavAreaId, NavData, NavPolygon,
    NavTile, NavWorld,
};

fn p(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0.0, z)
}

/// One 30x12 m walkable tile of 1 m cells.
fn floor() -> NavWorld {
    let cols = 30u16;
    let rows = 12u16;
    let stride = cols + 1;
    let mut vertices = Vec::new();
    for r in 0..=rows {
        for c in 0..=cols {
            vertices.push([f32::from(c), 0.0, f32::from(r)]);
        }
    }
    let at = |c: u16, r: u16| r * stride + c;
    let mut polygons = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            polygons.push(NavPolygon {
                indices: vec![at(c, r), at(c, r + 1), at(c + 1, r + 1), at(c + 1, r)],
                area: NavAreaId::WALKABLE,
            });
        }
    }
    let data = NavData {
        agent: AgentParams::default(),
        tile_size: 16.0,
        tiles: vec![NavTile {
            coord: (0, 0),
            vertices,
            polygons,
        }],
    };
    NavWorld::from_data(&data).expect("floor tile is valid")
}

fn crowd(
    world: &mut NavWorld,
    count: u16,
    goal: bool,
    params: AvoidanceParams,
) -> Vec<(NavAgentId, Vec3, Vec3)> {
    let mut agents = Vec::new();
    for i in 0..count {
        let start = p(1.5 + f32::from(i % 20) * 0.8, 1.0 + f32::from(i / 20) * 0.8);
        let id = world
            .add_agent(start, 0.3, 2.0, params)
            .expect("agent params are valid");
        world.set_goal(id, goal.then(|| p(27.0, 6.0)));
        agents.push((id, start, Vec3::ZERO));
    }
    agents
}

fn integrate(agents: &mut [(NavAgentId, Vec3, Vec3)], desired: &[(NavAgentId, Vec3)]) {
    for (id, velocity) in desired {
        if let Some(agent) = agents.iter_mut().find(|a| a.0 == *id) {
            agent.2 = *velocity;
            agent.1 += *velocity / 60.0;
        }
    }
}

fn bench_avoidance(c: &mut Criterion) {
    let mut group = c.benchmark_group("avoidance");
    for count in [50_u16, 100, 200, 400] {
        // Amortised cost per frame call with the default 20 Hz throttle.
        let mut world = floor();
        let mut agents = crowd(&mut world, count, true, AvoidanceParams::default());
        group.bench_function(format!("{count}_throttled_call"), |b| {
            b.iter(|| {
                let desired = world.update_agents(black_box(1.0 / 60.0), black_box(&agents));
                integrate(&mut agents, &desired);
                black_box(desired.len())
            });
        });
        // Every call a backend tick: the peak cost.
        let mut world = floor();
        world.set_avoidance_settings(AvoidanceSettings {
            avoid_hz: 0.0,
            path_hz: 4.0,
        });
        let mut agents = crowd(&mut world, count, true, AvoidanceParams::default());
        group.bench_function(format!("{count}_due_tick"), |b| {
            b.iter(|| {
                let desired = world.update_agents(black_box(1.0 / 60.0), black_box(&agents));
                integrate(&mut agents, &desired);
                black_box(desired.len())
            });
        });
        // No goals: agents sleep, the backend never ticks.
        let mut world = floor();
        let mut agents = crowd(&mut world, count, false, AvoidanceParams::default());
        group.bench_function(format!("{count}_no_goal"), |b| {
            b.iter(|| {
                let desired = world.update_agents(black_box(1.0 / 60.0), black_box(&agents));
                integrate(&mut agents, &desired);
                black_box(desired.len())
            });
        });
    }
    group.finish();
}

/// Neighbourhood-radius sweep at 200 agents, every call a backend tick
/// (folded in from the former ignored `profile_update_agents` test): how the
/// due-tick cost scales with the ORCA neighbourhood each agent considers.
fn bench_radius(c: &mut Criterion) {
    let mut group = c.benchmark_group("avoidance_radius");
    for radius in [0.1_f32, 1.0, 2.0, 5.0] {
        let mut world = floor();
        world.set_avoidance_settings(AvoidanceSettings {
            avoid_hz: 0.0,
            path_hz: 4.0,
        });
        let params = AvoidanceParams {
            neighbour_distance: radius,
            ..AvoidanceParams::default()
        };
        let mut agents = crowd(&mut world, 200, true, params);
        group.bench_function(format!("200_due_tick_r{radius}"), |b| {
            b.iter(|| {
                let desired = world.update_agents(black_box(1.0 / 60.0), black_box(&agents));
                integrate(&mut agents, &desired);
                black_box(desired.len())
            });
        });
    }
    group.finish();
}

#[cfg(feature = "mimalloc-global")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

criterion_group!(benches, bench_avoidance, bench_radius);
criterion_main!(benches);
