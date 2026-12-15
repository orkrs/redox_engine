//! ECS micro-benchmarks: `cargo bench -p redox_ecs`.

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use redox_ecs::{Entity, ParallelQuery, Query, Sparse, World};
use std::hint::black_box;

#[derive(Clone, Copy)]
struct Position(f32, #[allow(dead_code)] f32, #[allow(dead_code)] f32);
#[derive(Clone, Copy)]
struct Velocity(f32, #[allow(dead_code)] f32, #[allow(dead_code)] f32);
#[derive(Clone, Copy)]
struct Rare(u32);

const N: usize = 100_000;

fn populated() -> World {
    let mut world = World::new();
    for i in 0..N {
        world.spawn_bundle((Position(i as f32, 0.0, 0.0), Velocity(1.0, 0.0, 0.0)));
    }
    world
}

fn bench_spawn(c: &mut Criterion) {
    c.bench_function("spawn_bundle_100k", |b| b.iter(|| black_box(populated())));
}

fn bench_iterate(c: &mut Criterion) {
    let world = populated();
    let query = Query::<(&Position, &Velocity)>::new();
    c.bench_function("iter_100k", |b| {
        b.iter(|| {
            let mut sum = 0.0;
            for (p, v) in query.iter(&world) {
                sum += p.0 + v.0;
            }
            black_box(sum)
        })
    });
    c.bench_function("par_iter_100k", |b| {
        use rayon::iter::ParallelIterator;
        b.iter(|| {
            let sum: f32 = query.par_iter(&world).map(|(p, v)| p.0 + v.0).sum();
            black_box(sum)
        })
    });
}

fn bench_migration(c: &mut Criterion) {
    c.bench_function("add_component_10k", |b| {
        b.iter_batched(
            || {
                let mut world = World::new();
                let entities: Vec<_> = (0..10_000)
                    .map(|i| world.spawn_bundle((Position(i as f32, 0.0, 0.0),)))
                    .collect();
                (world, entities)
            },
            |(mut world, entities)| {
                for e in entities {
                    world.add_component(e, Velocity(0.0, 1.0, 0.0));
                }
                black_box(world)
            },
            BatchSize::LargeInput,
        )
    });
}

fn bench_despawn(c: &mut Criterion) {
    c.bench_function("despawn_10k", |b| {
        b.iter_batched(
            || {
                let mut world = World::new();
                let entities: Vec<_> = (0..10_000)
                    .map(|i| {
                        world.spawn_bundle((Position(i as f32, 0.0, 0.0), Velocity(1.0, 0.0, 0.0)))
                    })
                    .collect();
                (world, entities)
            },
            |(mut world, entities)| {
                for e in entities {
                    world.despawn(e);
                }
                black_box(world)
            },
            BatchSize::LargeInput,
        )
    });
}

fn bench_sparse(c: &mut Criterion) {
    c.bench_function("sparse_insert_10k", |b| {
        b.iter_batched(
            || {
                let mut world = World::new();
                world.register_sparse::<Rare>();
                let entities: Vec<_> = (0..10_000)
                    .map(|i| world.spawn_bundle((Position(i as f32, 0.0, 0.0),)))
                    .collect();
                (world, entities)
            },
            |(mut world, entities)| {
                for e in entities {
                    world.add_component(e, Rare(1));
                }
                black_box(world)
            },
            BatchSize::LargeInput,
        )
    });

    let mut world = World::new();
    world.register_sparse::<Rare>();
    for i in 0..10_000 {
        let e = world.spawn_bundle((Position(i as f32, 0.0, 0.0), Velocity(1.0, 0.0, 0.0)));
        world.add_component(e, Rare(i as u32));
    }
    let query = Query::<(Entity, &Position, Sparse<&Rare>)>::new();
    c.bench_function("sparse_query_10k", |b| {
        b.iter(|| {
            let mut sum = 0.0f32;
            let mut acc: u32 = 0;
            for (_e, p, r) in query.iter(&world) {
                sum += p.0;
                acc += r.0;
            }
            black_box((sum, acc))
        })
    });
}

#[cfg(feature = "mimalloc-global")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

criterion_group!(
    benches,
    bench_spawn,
    bench_iterate,
    bench_migration,
    bench_sparse,
    bench_despawn
);
criterion_main!(benches);
