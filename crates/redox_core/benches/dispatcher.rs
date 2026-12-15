//! Dispatcher micro-benchmarks (F12-05): `cargo bench -p redox_core --bench dispatcher`.
//!
//! Each iteration builds a fresh dispatcher (setup outside the timed
//! closure) and runs one frame, so order resolution is included — the
//! steady-state cost the F12-06 allocation audit targets.

use std::any::TypeId;
use std::hint::black_box;

use criterion::{BatchSize, Criterion, criterion_group, criterion_main};
use redox_core::dispatcher::{Dispatcher, Stage, SystemMeta};
use redox_ecs::World;

fn seq_dispatcher(count: usize) -> Dispatcher<()> {
    let mut d = Dispatcher::new();
    for _ in 0..count {
        d.add_system(Stage::Update, |_, _| {});
    }
    d
}

fn bench_seq(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatcher");
    for count in [1_usize, 10, 50] {
        group.bench_with_input(format!("seq_{count}_run"), &count, |b, &count| {
            b.iter_batched(
                || (seq_dispatcher(count), World::new(), ()),
                |(mut d, mut world, mut ctx)| {
                    d.run(&mut world, &mut ctx);
                    black_box(&d);
                },
                BatchSize::SmallInput,
            )
        });
    }
    group.bench_function("seq_10_timing_on", |b| {
        b.iter_batched(
            || {
                let mut d = seq_dispatcher(10);
                d.set_system_timing_enabled(true);
                (d, World::new(), ())
            },
            |(mut d, mut world, mut ctx)| {
                d.run(&mut world, &mut ctx);
                black_box(&d);
            },
            BatchSize::SmallInput,
        )
    });
    group.finish();
}

fn bench_parallel(c: &mut Criterion) {
    let mut group = c.benchmark_group("dispatcher");
    // Independent parallel systems (no declared access): one batch.
    group.bench_function("parallel_10_run", |b| {
        b.iter_batched(
            || {
                let mut d = Dispatcher::new();
                for _ in 0..10 {
                    d.add_system_parallel(
                        Stage::Update,
                        SystemMeta::new().parallel(true),
                        |_, _| {},
                    );
                }
                (d, World::new(), ())
            },
            |(mut d, mut world, mut ctx)| {
                d.run(&mut world, &mut ctx);
                black_box(&d);
            },
            BatchSize::SmallInput,
        )
    });
    // All writers of the same resource: forced into serial layers.
    group.bench_function("parallel_conflict_10_run", |b| {
        b.iter_batched(
            || {
                let mut d = Dispatcher::new();
                for _ in 0..10 {
                    d.add_system_parallel(
                        Stage::Update,
                        SystemMeta::new()
                            .parallel(true)
                            .writes(&[TypeId::of::<u8>()]),
                        |_, _| {},
                    );
                }
                (d, World::new(), ())
            },
            |(mut d, mut world, mut ctx)| {
                d.run(&mut world, &mut ctx);
                black_box(&d);
            },
            BatchSize::SmallInput,
        )
    });
    group.finish();
}

fn bench_run_if_false(c: &mut Criterion) {
    c.bench_function("run_if_false_10", |b| {
        b.iter_batched(
            || {
                let mut d = Dispatcher::new();
                for _ in 0..10 {
                    d.add_system_if(Stage::Update, |_, _| false, |_, _| {});
                }
                (d, World::new(), ())
            },
            |(mut d, mut world, mut ctx)| {
                d.run(&mut world, &mut ctx);
                black_box(&d);
            },
            BatchSize::SmallInput,
        )
    });
}

#[cfg(feature = "mimalloc-global")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

criterion_group!(benches, bench_seq, bench_parallel, bench_run_if_false);
criterion_main!(benches);
