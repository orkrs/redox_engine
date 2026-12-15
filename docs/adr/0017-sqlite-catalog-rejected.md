# ADR 0017: SQLite editor catalog measured and rejected as the query path

Status: accepted (F9-09 pilot; measured 2026-12-15 on Linux, Intel Core
i5-12400F, release profile, `cargo test -p redox_editor_assets --features
catalog-sqlite --release --lib catalog_locates -- --ignored --nocapture`)

## Context

F9-09 piloted SQLite (rusqlite, bundled) as the editor metadata store:
`<project>/.redox/editor.db`, WAL mode, `PRAGMA user_version` migrations,
`assets`/`refs`/`thumbs` tables, bulk-filled from the registry scan by
`AssetService::enable_catalog_db` (feature `catalog-sqlite`, off by
default). `.meta` sidecars remain the source of truth; deleting the database
rebuilds an empty catalog cleanly (test-covered).

Measured on 12 000 synthetic catalog rows:

| Operation | Time |
|---|---|
| Populate 12 000 rows (one transaction) | 23.4 ms |
| SQL text+kind query (67 hits, mean of 50) | 1.500 ms |
| In-memory Vec scan, same predicate (mean of 50) | 0.166 ms |

Populating is cheap enough to hide under a registry scan (which reads and
hashes every file). But the filtered browser query is ~9x *slower* from
SQLite than scanning the already-resident `BrowserEntry` vec: per-query
statement/row-mapping overhead dominates at this scale, and the
case-insensitive text predicate cannot use the path index.

## Decision

**Reject SQLite as the browser query path.** Neither adoption criterion is
met (filtered query ≥5x faster at 10k+ assets). The in-memory registry +
sidecars stay the editor's metadata model. The pilot code stays behind
`catalog-sqlite`, off by default, as the measured experiment record.

Rationale: at realistic project sizes (≤ tens of thousands of assets) the
entries are already in RAM for the browser; a database round-trip per
keystroke-filter is strictly worse. SQLite would start paying off only for
cross-table joins (refs by asset at scale) or 100k+ asset catalogs where
the vec itself is the problem — neither is today's editor.

## Consequences

- `catalog_db.rs` and `enable_catalog_db` remain available behind the
  feature for future experiments (tags, reference-graph queries); nothing
  in the default build links SQLite.
- Revisit triggers: projects crossing ~100k assets, a demonstrated need for
  indexed reference queries over `refs`, or tag metadata that must survive
  sidecar-less workflows. Re-measure against the numbers above first.
