//! Commands micro-benchmarks (F12-05): `cargo bench -p redox_ecs --bench commands`.
//!
//! Recording (`Commands`) and applying (`CommandQueue::apply`) measured
//! separately: recording is one heap `Box` per op, applying runs them.

use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use redox_ecs::{CommandQueue, Commands, Entity, World};

#[derive(Clone, Copy)]
struct Position(f32, f32, f32);
#[derive(Clone, Copy)]
struct Velocity(f32, f32, f32);

const N: usize = 1_000;

fn populated(count: usize) -> (World, Vec<Entity>) {
    let mut world = World::new();
    let entities: Vec<_> = (0..count)
        .map(|i| world.spawn_bundle((Position(i as f32, 0.0, 0.0),)))
        .collect();
    (world, entities)
}

fn bench_record_spawn(c: &mut Criterion) {
    let mut group = c.benchmark_group("commands");
    group.bench_function(format!("record_spawn_{N}"), |b| {
        b.iter_batched(
            || (World::new(), CommandQueue::new()),
            |(world, mut queue)| {
                {
                    let mut cmds = Commands::new(&world, &mut queue);
                    for _ in 0..N {
                        cmds.spawn((Position(0.0, 0.0, 0.0),));
                    }
                }
                black_box(queue.len())
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function(format!("record_apply_spawn_{N}"), |b| {
        b.iter_batched(
            || (World::new(), CommandQueue::new()),
            |(mut world, mut queue)| {
                {
                    let mut cmds = Commands::new(&world, &mut queue);
                    for _ in 0..N {
                        cmds.spawn((Position(0.0, 0.0, 0.0),));
                    }
                }
                queue.apply(&mut world);
                black_box(queue.len())
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function(format!("record_despawn_{N}"), |b| {
        b.iter_batched(
            || {
                let (world, entities) = populated(N);
                (world, entities, CommandQueue::new())
            },
            |(world, entities, mut queue)| {
                {
                    let mut cmds = Commands::new(&world, &mut queue);
                    for e in &entities {
                        cmds.despawn(*e);
                    }
                }
                black_box(queue.len())
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function(format!("record_apply_despawn_{N}"), |b| {
        b.iter_batched(
            || {
                let (world, entities) = populated(N);
                (world, entities, CommandQueue::new())
            },
            |(mut world, entities, mut queue)| {
                {
                    let mut cmds = Commands::new(&world, &mut queue);
                    for e in &entities {
                        cmds.despawn(*e);
                    }
                }
                queue.apply(&mut world);
                black_box(queue.len())
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function(format!("record_insert_{N}"), |b| {
        b.iter_batched(
            || {
                let (world, entities) = populated(N);
                (world, entities, CommandQueue::new())
            },
            |(world, entities, mut queue)| {
                {
                    let mut cmds = Commands::new(&world, &mut queue);
                    for e in &entities {
                        cmds.insert(*e, Velocity(1.0, 0.0, 0.0));
                    }
                }
                black_box(queue.len())
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

#[cfg(feature = "mimalloc-global")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

criterion_group!(benches, bench_record_spawn);
criterion_main!(benches);
