# ADR 0010: Relations live in side storage; pairs-in-archetype only for profiled hot relations

Status: accepted (gate D4; see spec F4-08)

## Context

Phase 4 needed typed entity->entity relations (parenting-style links,
ownership, attachment) with reverse lookup and despawn cascades. Two designs:

- **Side storage (Friflo-style):** one table per relation kind outside the
  archetypes — forward index (source -> targets) + reverse index
  (target -> sources). Lookups are O(1) hash probes; the entity's archetype
  never changes when an edge is added or removed. Cost: edges are not
  columns, so a query cannot fuse relation traversal with component scans,
  and every edge costs two hash entries.
- **Pairs in archetype (Flecs-style):** `(ChildOf, Parent)` is itself a
  component pair; the entity migrates archetypes per distinct target. Query
  fusion is free, but each relation kind × target combination fragments
  archetypes (the exact pressure F4-04/F4-07 were built to relieve), and our
  type-erased columns keyed by `TypeId` have no pair identity today.

## Decision

Side storage first, as implemented in `crates/redox_ecs/src/relations.rs`:
`register_relation::<R>(RelationDesc)` with per-kind cascade policy
(`cascade_source_deletes_targets`, `cascade_target_deletes_sources`);
`add_relation`/`remove_relation`/`relations_of`/`sources_of`; edges are
deduplicated, cleaned up on despawn of either endpoint, and cascades are
transitive and cycle-safe. The existing `Parent`/`Children` hierarchy
components are untouched — relations are an orthogonal mechanism, not a
replacement (a hierarchy IS-A relation would be the most expensive Flecs
feature; prefab v1 in F4-10 deliberately avoids it).

Pairs-in-archetype may be added later **only** for a relation kind with a
profile showing side-storage lookups on a hot path. The gate for that
migration is a measured benchmark, not analogy with Flecs.

## Consequences

- Relation queries are World API calls, not `QueryData` fetches; combining
  relation traversal with component queries is caller-side joins (same
  limitation class as sparse filters, F4-07).
- Despawn pays one reverse-index walk per registered kind that touches the
  entity; worlds with no relations pay a single empty-map check.
- Known semantic edge: cascades trigger on `World::despawn`; removing an
  entity's last component cleans its edges without cascading (documented in
  `relations.rs` tests).
