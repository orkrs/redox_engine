# ADR 0009: Hardware ray-traced GI is deferred until ray query is stable in wgpu

Status: accepted (spike measured, decision recorded 2026-12-14; see spec GI-05)

## Context

GI-05 proposed hardware ray-traced DDGI: probe tracing by `rayQuery` against a BLAS/TLAS
scene instead of the software SDF march of GI-01. The two-day spike (spec step 1,
`crates/redox_render/tests/gi_rt_spike.rs`) measured the target adapter, an RTX 4060 Ti:

- `wgpu::Features::EXPERIMENTAL_RAY_QUERY` **is present** on this adapter.
- In wgpu 30 the feature is still experimental: unstable API surface, Vulkan-only, and
  enabling it raises the minimum hardware/driver bar for every user of the renderer.
- The SDF path (GI-01) already fills the same `ray_data` interface and runs everywhere.

## Decision

RT-GI is not implemented now. Steps 2–4 of GI-05 (scene acceleration structures, RT probe
tracing, benchmarks) are not written. The SDF path remains the only GI trace path.

Revisit when ray query becomes a stable, non-experimental wgpu feature. If it ever ships,
it must enter as an optional backend selected on adapters that report the feature — never
as a required feature (same rule as other experimental capabilities).

## Consequences

- No RT code, shaders or device features in the renderer; the spike test stays as the
  permanent availability probe.
- GI quality limits that RT would have fixed (thin-wall leakage, F3-05) are addressed on
  the SDF path instead (probe density near walls, Chebyshev by visibility texture).
- GI-03 in `KNOWN_LIMITS.md` shares this row: both stay ⛔ until a stable feature exists.
