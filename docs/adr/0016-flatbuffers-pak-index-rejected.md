# ADR 0016: FlatBuffers pak index measured and rejected; manual index stays

Status: accepted (F9-08 pilot; measured 2026-12-15 on Linux, Intel Core
i5-12400F, release profile, `cargo test -p redox_asset --features
pak-fb-index --release --test pak_fb fb_index_sizes -- --ignored
--nocapture`)

## Context

F9-08 piloted FlatBuffers for the `.pak` index — the one hot format the spec
named. Schema `crates/redox_asset/schemas/pak_index.fbs` (entries: name,
offset, stored/raw sizes, hash, codec), code generated with flatc v26.12.11
and committed (`src/pak_index_generated.rs`). The writer gained
`PakWriter::set_fb_index` (format version 3, behind the `pak-fb-index`
feature); the reader verifies with the FlatBuffers verifier and cross-checks
the header entry count, sharing all validation with the manual parser.
Corruption sweeps (every index byte flipped, every truncation) never panic.

Measured on identical entry sets (LZ4 entries, same data section):

| Entries | Manual pak | FB pak | Manual open | FB open |
|---|---|---|---|---|
| 100 | 6 314 B | 7 854 B | 0.014 ms | 0.019 ms |
| 1 000 | 63 914 B | 78 954 B | 0.182 ms | 0.228 ms |
| 10 000 | 648 914 B | 798 954 B | 2.170 ms | 2.695 ms |
| 50 000 | 3 288 914 B | 4 038 954 B | 12.343 ms | 14.954 ms |

The FlatBuffers index is ~23% larger at every scale (vtable and offset
overhead per entry beats the manual layout's tight packing) and ~21%
slower to open (verification plus table walking vs. a sequential scan).
Lookup by name is unchanged (both build the same `BTreeMap`).

## Decision

**Reject FlatBuffers for the pak index.** Neither adoption criterion is met
(parse ≥2x faster, or index ≤ manual size at 50k entries). The manual
version-2 index remains the only default; version-3 FB archives stay
readable only in builds with `pak-fb-index`, and the writer falls back to
manual without the feature.

Rationale: the manual parser is ~50 lines and already linear; FlatBuffers
buys schema evolution we do not need for a frozen 6-field record, at a
confirmed size and speed cost, plus a `flatc` regeneration step in the
release process.

## Consequences

- `schemas/pak_index.fbs`, the generated code, and the version-3 reader stay
  as the measured experiment record; nothing enables them by default.
- Revisit only if a future format needs real schema evolution (new per-entry
  fields across versions) where generated accessors beat hand migration, and
  re-measure against the numbers above first.
