# ADR 0021: Tracy profiling via opt-in `tracy-client` in a leaf shim crate

Status: accepted (F12-01; autonomous decision within the owner's Phase 12
scope, owner pre-approval of `tracy-client` as a leaf utility recorded in
`IDEAL_ENGINE_SPEC.md`, 2026-12-15)

## Context

Phase 12 (F12-01) requires the frame to be decomposable in an external
profiler: CPU zones per system (joining the F4-01 `SystemTiming` surface in
the dispatcher) and GPU zones from the renderer's existing timestamp queries,
with **zero overhead when the feature is off** and a CI smoke test proving
zones don't crash or hang with no Tracy server attached.

Constraint: dependency direction. `redox_core` depends on `redox_render` and
`redox_ecs`; neither may depend back. A Tracy shim inside `redox_core` would
be unusable from `redox_render` (GPU zones) and vice versa. A new external
crate also requires an ADR (spec rule) even though the owner pre-approved
`tracy-client` as a leaf utility.

## Decision

- **New leaf crate `redox_profile`** — the only place that names
  `tracy-client`. It exposes `init()`, `is_running()`, `is_connected()`,
  `frame_mark()`, a `Zone` RAII guard and `zone_named()`/`zone!`, and
  re-exports `tracy_client` behind the feature for downstream GPU wiring.
  Feature off: every entry point is a compile-time no-op (empty guard), so
  instrumented call sites pay nothing.
- **Dependency:** `tracy-client =0.19.1` pinned exactly (client/sys protocol
  pairing is not semver; server ≥ 0.11.1), `default-features = false` with
  `enable + ondemand + only-localhost`. Rationale: default features broadcast
  discovery on the LAN and transfer source/machine code; `ondemand` collects
  only while a server is connected, so CI/headless runs accumulate nothing
  and cannot hang (`flush-on-exit` deliberately not enabled). License of
  `tracy-client-sys` is `(MIT OR Apache-2.0) AND BSD-3-Clause` — all
  components are in the workspace deny allow-list.
- **Guard safety:** the raw `span!` macro panics when no client runs, so the
  shim never calls it; zones check `Client::running()` first and degrade to
  inert guards. `init()` is idempotent and keeps the handle in a `OnceLock`
  for the process lifetime (dropping the last handle discards the trace).
- **CPU zones:** at the three live dispatcher invocation sites (sequential,
  inline parallel, parallel batch), named by system label or `#idx` — the
  same name source as `SystemTiming`. Zones are independent of the
  `system_timing_enabled` gate; the feature is the gate.
- **GPU zones:** `redox_render`'s `GpuProfiler` ends one Tracy GPU span per
  timestamp interval (between consecutive boundary marks, the existing
  granularity), creates the GPU context lazily at the first harvest with the
  adapter's backend (Vulkan/Dx12/Gl; Metal gets no GPU zones — no Tracy
  context type exists for it), uploads tick pairs at harvest and re-syncs the
  GPU clock. Frame marks are emitted after present in the examples.
- **Rejected alternatives:** the `wgpu-profiler` crate (duplicates the
  existing `GpuProfiler` readback path); the `profiling` crate already
  transitive via wgpu-hal (no GPU bridge, and naming it directly still needs
  a shim).
- **CI smoke:** `cargo test -p redox_profile --features tracy` (init with no
  server: running, unconnected, zones/marks neither panic nor hang) and
  `cargo test -p redox_core --features tracy dispatcher` (timings still
  populated with zones active), plus `cargo deny check` over the feature
  graph. Seeing a real trace requires an external Tracy server and a GPU —
  manual acceptance, recorded in `docs/PROFILING.md` (F12-02).

## Consequences

- Enabling `tracy` anywhere pulls a C++ build (`tracy-client-sys` via `cc`)
  into that build — acceptable for an opt-in dev feature, stated here so
  downstream consumers know before flipping it.
- With the feature on and no server, cost is a `Client::running()` check plus
  a no-op span construction per system/frame — small but nonzero. "Zero
  overhead" applies to the feature-off build only.
- A casual `cargo update` must not float the pin: the exact `=0.19.1` in
  `[workspace.dependencies]` is load-bearing.
- Revisit/remove if: Tracy upstream breaks the client/sys pairing again, or
  the engine grows its own profiler transport. Removing the feature is a
  delete-the-crate operation by design (all `tracy_client` names are behind
  `redox_profile`).
