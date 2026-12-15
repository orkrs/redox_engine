# ADR 0023: mimalloc gate — measured and rejected as default allocator

Status: accepted (F12-04; autonomous decision within the owner's Phase 12
scope, owner pre-approval of `mimalloc` as a leaf utility recorded in
`IDEAL_ENGINE_SPEC.md`, 2026-12-15)

## Context

Phase 12 (F12-04) put a hard gate on the global allocator: adopt mimalloc
only with a >10% geomean win over the allocation-heavy criterion set (F12-05)
without peak-RSS growth over 5%. Grey zone (5–10%) also rejects. The gate
exists because mimalloc retains arenas and purges lazily — its speed story
is well known, its resident-set story on churn-heavy workloads is the risk.

## Method

- `mimalloc =0.1.52`, `default-features = false`, features `["v2"]` (the
  crate's default is empty = upstream v1 branch; `secure`/`override` off).
  License MIT (deny allow-listed; `cargo deny check` green over the graph).
- Per-crate feature `mimalloc-global = ["dep:mimalloc"]` with the
  `#[global_allocator]` static in each bench root only (9 bench binaries).
  No production code touched during measurement.
- Interleaved A/B/A/B ×3 per binary on one machine (Linux, i5-12400F,
  release profile, commit `7491272` + this change), `--sample-size 30
  --warm-up-time 1 --measurement-time 2`; per-bench median of the 3
  `estimates.json` means per arm. Peak RSS per binary: 5 runs under
  `wait4` (`ru_maxrss`), median.
- Decision rule (fixed before measuring): accept iff geomean ≥ +10% AND no
  bench regresses >5% AND median peak-RSS growth ≤ +5%.

## Results

- **Geomean delta: +5.57%** over 54 benches — the 5–10% grey zone: reject.
- **Worst bench:** `redox_ecs/world add_component_10k` **−8.4%** — past the
  −5% per-bench bound.
- **Peak RSS:** every one of the 9 binaries grew; median **+58.2%**, max
  **+225.7%** (`redox_core/dispatcher`: 413,800 → 1,347,668 KiB under
  millions of tiny dispatcher alloc/free cycles — mimalloc arena retention
  with lazy purge is exactly the failure mode the gate was written for).
- Where mimalloc genuinely wins: `Commands` recording (`record_despawn_1000`
  +66.7%, `record_insert_1000` +66.1% — one `Box` per op), dispatcher
  micro-runs (`run_if_false_10` +34.3%, `seq_10_run` +24.5%),
  `spawn_bundle_100k` +14.5%, `pak_open_1000` +15.5%. Where it loses or is
  flat: compute-bound work (skinning, nav, KTX2 decode) and archetype
  migration (−8.4%).

## Decision

**Reject mimalloc as the default/global allocator.** The gate fails all
three criteria independently (speed in the grey zone, one bench past the
regression bound, RSS growth 4–45× over the limit on every binary).

The measurement scaffolding stays: `mimalloc-global` remains an opt-in
per-crate feature wired into the bench roots, so a future allocator
re-test (new mimalloc major, purge-tuning options such as
`MI_OPTION_PURGE_DELAY`, or a workload that is allocation-dominated with
RSS headroom) reruns the same protocol instead of re-deriving it. If a
future gate passes, enablement is per-binary-root (editor, cook, examples)
— never from a library crate's default features.

Revisit triggers: mimalloc v3 / new purge behaviour; F12-06 fixing the
hottest allocation sites changes the workload mix enough to re-measure;
a shipped game whose profile is recording-heavy (Commands-style) rather
than churn-heavy.

## Per-bench numbers (ns/iter medians, A = system, B = mimalloc v2)

| Bench | A | B | Delta |
|---|---|---|---|
| `redox_anim/skinning` clip_sample_128_bones | 8,721 | 8,628 | +1.1% |
| `redox_anim/skinning` clip_sample_64_bones | 4,316 | 4,315 | +0.0% |
| `redox_anim/skinning` clip_sampler_into_128_bones | 7,102 | 6,882 | +3.1% |
| `redox_anim/skinning` deform_into_50k_vertices | 502,127 | 510,046 | -1.6% |
| `redox_anim/skinning` deform_morphed_all_into_50k_vertices | 883,871 | 878,940 | +0.6% |
| `redox_anim/skinning` pose_skin_matrices_64_bones | 1,174 | 1,189 | -1.3% |
| `redox_asset/ktx2` ktx2_load_bc7/1024px_stored | 60,141 | 56,640 | +5.8% |
| `redox_asset/ktx2` ktx2_load_bc7/1024px_zstd_25pct | 2,409,849 | 2,438,113 | -1.2% |
| `redox_asset/ktx2` ktx2_load_bc7/4096px_stored | 1,063,998 | 1,071,673 | -0.7% |
| `redox_asset/ktx2` ktx2_load_bc7/4096px_zstd_26pct | 39,963,114 | 41,765,201 | -4.5% |
| `redox_asset/load` asset_load/pak_open_1000 | 168,006 | 142,005 | +15.5% |
| `redox_asset/load` asset_load/pak_read_entry | 333 | 340 | -2.0% |
| `redox_asset/load` content_hash_1mib | 66,632 | 67,073 | -0.7% |
| `redox_asset/load` gltf_load_empty_scene | 345 | 351 | -1.6% |
| `redox_asset/load` image_decode_512_png | 991,740 | 998,843 | -0.7% |
| `redox_core/dispatcher` dispatcher/parallel_10_run | 1,791 | 1,547 | +13.7% |
| `redox_core/dispatcher` dispatcher/parallel_conflict_10_run | 4,509 | 4,085 | +9.4% |
| `redox_core/dispatcher` dispatcher/seq_10_run | 332 | 251 | +24.5% |
| `redox_core/dispatcher` dispatcher/seq_10_timing_on | 1,772 | 1,487 | +16.1% |
| `redox_core/dispatcher` dispatcher/seq_1_run | 182 | 175 | +3.7% |
| `redox_core/dispatcher` dispatcher/seq_50_run | 573 | 551 | +3.9% |
| `redox_core/dispatcher` run_if_false_10 | 375 | 246 | +34.3% |
| `redox_ecs/commands` commands/record_apply_despawn_1000 | 53,046 | 42,250 | +20.4% |
| `redox_ecs/commands` commands/record_apply_spawn_1000 | 104,404 | 98,188 | +6.0% |
| `redox_ecs/commands` commands/record_despawn_1000 | 16,265 | 5,418 | +66.7% |
| `redox_ecs/commands` commands/record_insert_1000 | 16,279 | 5,521 | +66.1% |
| `redox_ecs/commands` commands/record_spawn_1000 | 59,547 | 51,167 | +14.1% |
| `redox_ecs/world` add_component_10k | 683,685 | 741,046 | -8.4% |
| `redox_ecs/world` despawn_10k | 423,182 | 418,790 | +1.0% |
| `redox_ecs/world` iter_100k | 857,894 | 859,500 | -0.2% |
| `redox_ecs/world` par_iter_100k | 273,955 | 260,189 | +5.0% |
| `redox_ecs/world` sparse_insert_10k | 258,999 | 258,503 | +0.2% |
| `redox_ecs/world` sparse_query_10k | 183,438 | 188,975 | -3.0% |
| `redox_ecs/world` spawn_bundle_100k | 11,397,242 | 9,739,627 | +14.5% |
| `redox_nav/avoidance` avoidance/100_due_tick | 1,045,605 | 1,056,413 | -1.0% |
| `redox_nav/avoidance` avoidance/100_no_goal | 296,739 | 297,551 | -0.3% |
| `redox_nav/avoidance` avoidance/100_throttled_call | 356,914 | 362,621 | -1.6% |
| `redox_nav/avoidance` avoidance/200_due_tick | 2,252,005 | 2,238,311 | +0.6% |
| `redox_nav/avoidance` avoidance/200_no_goal | 588,778 | 593,576 | -0.8% |
| `redox_nav/avoidance` avoidance/200_throttled_call | 778,852 | 766,240 | +1.6% |
| `redox_nav/avoidance` avoidance/400_due_tick | 3,278,948 | 3,159,931 | +3.6% |
| `redox_nav/avoidance` avoidance/400_no_goal | 879,105 | 867,659 | +1.3% |
| `redox_nav/avoidance` avoidance/400_throttled_call | 1,117,441 | 1,092,254 | +2.3% |
| `redox_nav/avoidance` avoidance/50_due_tick | 462,271 | 468,599 | -1.4% |
| `redox_nav/avoidance` avoidance/50_no_goal | 139,438 | 137,731 | +1.2% |
| `redox_nav/avoidance` avoidance/50_throttled_call | 160,919 | 167,399 | -4.0% |
| `redox_nav/avoidance` avoidance_radius/200_due_tick_r0.1 | 347,289 | 355,281 | -2.3% |
| `redox_nav/avoidance` avoidance_radius/200_due_tick_r1 | 1,035,968 | 985,196 | +4.9% |
| `redox_nav/avoidance` avoidance_radius/200_due_tick_r2 | 2,282,829 | 2,259,529 | +1.0% |
| `redox_nav/avoidance` avoidance_radius/200_due_tick_r5 | 8,627,098 | 8,556,847 | +0.8% |
| `redox_nav/nav_systems` nav_systems/avoid_move_200 | 166,841 | 146,213 | +12.4% |
| `redox_nav/nav_systems` nav_systems/avoid_move_50 | 64,409 | 43,607 | +32.3% |
| `redox_render/meshlets` build_vg_asset/32k_triangles | 41,531,602 | 43,469,693 | -4.7% |
| `redox_render/meshlets` build_vg_asset/8k_triangles | 10,166,428 | 10,236,066 | -0.7% |

## Peak RSS per bench binary (KiB, median of 5)

| Binary | A | B | Growth |
|---|---|---|---|
| `redox_anim/skinning` | 24,332 | 38,500 | +58.2% |
| `redox_asset/ktx2` | 87,796 | 105,260 | +19.9% |
| `redox_asset/load` | 15,984 | 22,252 | +39.2% |
| `redox_core/dispatcher` | 413,800 | 1,347,668 | +225.7% |
| `redox_ecs/commands` | 12,888 | 20,248 | +57.1% |
| `redox_ecs/world` | 23,248 | 55,984 | +140.8% |
| `redox_nav/avoidance` | 14,260 | 23,116 | +62.1% |
| `redox_nav/nav_systems` | 13,800 | 21,252 | +54.0% |
| `redox_render/meshlets` | 17,704 | 28,052 | +58.5% |
