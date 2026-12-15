//! ECS nav-system benchmarks (F12-05): `cargo bench -p redox_nav --bench nav_systems`.
//!
//! The systems path (`nav_avoid_system` + `nav_move_system` over a populated
//! `World` with `NavWorld` resource) as opposed to the backend-only
//! `avoidance` bench. Setup warms the systems once (agent registration)
//! outside the timed closure; each iteration is one frame of both systems.

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use redox_ecs::World;
use redox_math::{Transform, Vec3};
use redox_nav::{
    AgentClass, AgentParams, NavAgent, NavAreaId, NavData, NavPolygon, NavTarget, NavTile,
    NavWorld, nav_avoid_system, nav_move_system,
};

fn p(x: f32, z: f32) -> Vec3 {
    Vec3::new(x, 0.0, z)
}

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

fn populated(count: usize) -> World {
    let mut world = World::new();
    world.insert_resource(floor());
    for i in 0..count {
        let start = p(1.5 + (i % 20) as f32 * 0.8, 1.0 + (i / 20) as f32 * 0.8);
        world.spawn_bundle((
            NavAgent {
                class: AgentClass(0),
                radius: 0.3,
                height: 1.8,
                speed: 2.0,
                accel: 8.0,
            },
            Transform {
                translation: start,
                ..Default::default()
            },
            NavTarget(p(27.0, 6.0)),
        ));
    }
    // Warm-up (untimed): registers backend agents and primes the throttle.
    nav_avoid_system(&mut world, 1.0 / 60.0);
    nav_move_system(&mut world, 1.0 / 60.0);
    world
}

fn bench_systems(c: &mut Criterion) {
    let mut group = c.benchmark_group("nav_systems");
    for count in [50_usize, 200] {
        group.bench_with_input(format!("avoid_move_{count}"), &count, |b, &count| {
            b.iter_batched(
                || populated(count),
                |mut world| {
                    nav_avoid_system(&mut world, black_box(1.0 / 60.0));
                    nav_move_system(&mut world, black_box(1.0 / 60.0));
                    black_box(&world);
                },
                BatchSize::LargeInput,
            )
        });
    }
    group.finish();
}

#[cfg(feature = "mimalloc-global")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

criterion_group!(benches, bench_systems);
criterion_main!(benches);
