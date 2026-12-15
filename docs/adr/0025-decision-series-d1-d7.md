# ADR 0025: decision series D1–D7 consolidated

Status: accepted (F14-04; the gate decisions from `IDEAL_ENGINE_SPEC.md` §3,
recorded as ADRs with links to where each landed)

This ADR does not introduce new decisions; it fixes the gate table as the
single record of what was decided, when, and where the evidence lives.

| ID | Decision | Outcome | Evidence / implementing ADR |
|---|---|---|---|
| D1 | Stay on wgpu vs move to ash + gpu-allocator | **Stay on wgpu.** VMA strategies (TLSF/linear, `VirtualBlock`) port onto `wgpu::Buffer` suballocators (F2-12: TransientPool + staging ring). Versions carry the `+wgpu` mark; the future own-stack migration is a major bump. | Spec §3/D1; `0023` (allocator gate measured on wgpu buffers), `0024` (stack mark); revisit only on profile-proven impossibility of budgets/suballocations on wgpu. |
| D2 | Bevy dependency vs own mechanisms | **Forbidden (hard owner rule, 2026-12-14).** Own implementations only, in the spirit of the patterns. | Not revisitable by design; no ADR needed beyond this record. |
| D3 | Sparse components now (F4-07) or defer | **Done when F4-04/F4-05 landed** (sparse components + queries in `redox_ecs::sparse`). | Phase 4 record in CHANGELOG; trigger was gameplay-shaped sparse data arriving with the ECS maturity work. |
| D4 | Relations: side-storage (Friflo) vs archetype pairs | **Side-storage.** Pairs reserved for profile-proven hot relations only. | ADR 0010. |
| D5 | Slang as authoring language | **Gated, not adopted.** WGSL emitter still experimental, compiler heavy; offline `slangc` in cook allowed only on proven generics/modules need, pinned + naga-validated (F9-11 gate exists). | Spec §3/D5 (owner delegation 2026-12-14); no slang in the tree today. |
| D6 | Own spatial audio vs Steam Audio FFI; FlatBuffers/SQLite pilots | **Own spatial (Steam/OpenAL-shaped) kept** — `0014` (proposed, pending owner QA rows). **FlatBuffers rejected** by measurement (`0016`). **SQLite rejected** as query path by measurement (`0017`). | ADR 0014 / 0016 / 0017; F8-09, F9-08, F9-09. |
| D7 | Multiplayer in engine scope | **In scope (owner decision 2026-12-14).** NET-02 replication + NET-03 prediction shipped in Phase 10; transport hardened in `0018`. | ADR 0008 (networking), ADR 0018 (HELLO cookie/fragmentation); Phase 10 record. |

## Consequences

- Future changes to any row above supersede this ADR explicitly (new ADR
  referencing the D-number), per the spec's gate table.
- `IDEAL_ENGINE_SPEC.md` §3 remains the historical record of the defaults
  before each decision; this file is the current-state index.
