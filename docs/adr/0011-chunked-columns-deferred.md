# ADR 0011: Keep growing contiguous columns; 16 KiB chunked storage deferred

Status: accepted (F4-06; numbers from `cargo bench -p redox_ecs --bench world -- --quick`, RTX-era workstation, this repo @ wave B2)

## Context

F4-06 asked whether archetype columns should migrate from single
doubling-growth allocations (`Column` in `archetype/column.rs`: one
contiguous `data` buffer, capacity 8 doubling via `realloc`) to fixed
16 KiB chunks (Arch-style) with a minimum-entities floor. Chunked storage
bounds growth spikes (no whole-column memcpy on realloc) and caps per-chunk
cache footprint; it costs an indirection on every access (chunk index +
offset), cross-chunk swap-remove logic, and chunk stitching in iterators
and parallel splits.

## Measured baseline (current growing columns)

| Bench | Time | Per entity |
|---|---|---|
| `spawn_bundle_100k` (2 comps) | 11.97 ms | ~120 ns |
| `iter_100k` (tuple fetch) | 934 µs | ~9.3 ns |
| `par_iter_100k` | 290 µs | ~2.9 ns (3.2x vs seq) |
| `add_component_10k` (migration, warm F4-04 cache) | 701 µs | ~70 ns |
| `sparse_insert_10k` (F4-07, no migration) | 250 µs | ~25 ns |
| `sparse_query_10k` (mixed dense+sparse) | 186 µs | ~19 ns |

Growth cost is amortized O(1) per push: doubling copies each byte O(1)
times over the column's life (~24 MB total memcpy building a 100k-row
two-column archetype — sub-millisecond aggregate, spread across spawns).
Iteration and `par_iter` operate on one contiguous span: hardware prefetch
is trivial and parallel splitting is a row-range partition.

## Decision

**Stay with growing contiguous columns.** No migration now. The measured
paths show no realloc pathology at realistic archetype sizes, and chunked
storage would tax the two hottest operations (iteration fetch and parallel
iteration) to fix a cost that is currently amortized away. Structural-change
pressure is already relieved where it matters: F4-04 transition cache makes
repeat migrations ~70 ns/entity-set, and F4-07 sparse sets handle rare
components without archetype churn at ~25 ns/insert.

Revisit triggers (any one reopens this ADR):

- a profiled archetype exceeding ~1M rows, or a trace showing realloc
  memcpy spikes on the frame critical path;
- `par_iter` scaling plateau attributable to single-span partitioning;
- a measured cache-miss problem in iteration that chunking demonstrably
  fixes on the same bench suite (same numbers required, before/after).

If migration is ever accepted, it is a separate spec chain (storage,
`swap_remove`, iterators, par_iter, and the render extraction cache's
tick-based validity all touch column internals) — not a drop-in swap.
