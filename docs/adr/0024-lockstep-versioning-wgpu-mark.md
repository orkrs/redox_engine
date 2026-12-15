# ADR 0024: lockstep versioning with a stack mark (`+wgpu`); ash migration is a major bump

Status: accepted (F13-03; autonomous decision within the owner's Phase 13
scope, stack direction confirmed by the owner 2026-12-15)

## Context

Phase 13 (F13-03) asked for a versioning decision: workspace lockstep 0.x
versus independent per-crate patch versions (the BRUTAL model). The owner
also directed that versions carry a stack mark — `wgpu` now — because the
long-term plan is to migrate from wgpu to an own ash + gpu-allocator stack
(spec D1 revisit condition: proven-by-profile impossibility of budgets/
suballocations on wgpu; F2-12 meanwhile showed the VMA strategies port onto
`wgpu::Buffer`).

## Decision

- **Lockstep:** all workspace crates share one version, bumped together.
  Pre-1.0 there is no per-crate stability promise to protect; consumers use
  the workspace from git, where coherent cross-crate versions matter more
  than independent patch cadence. Per-crate independence is revisited at
  1.0 (or abandoned deliberately then).
- **Stack mark in the version:** the version carries semver build metadata
  naming the graphics stack — currently `0.2.0+wgpu`. Build metadata does
  not affect precedence, but it is part of the version string everywhere it
  is printed (lockfile, `cargo publish` output, this repo's tags and
  changelog headings): `0.2.0+wgpu` unambiguously means "the wgpu-stack
  build". The crates.io registry normalizes build metadata on publish;
  the in-repo versions, git tag and changelog heading are the authoritative
  mark.
- **The ash migration is a major bump:** moving to the own
  ash + gpu-allocator stack changes the mark (`+wgpu` dropped; the new
  stack's mark decided in that change's ADR) and bumps major — to 1.0 if
  still pre-1.0 at that point, otherwise to the next major. No silent
  stack swaps inside a minor/patch.
- **Bump procedure:** sweep `^version = "..."` in every `crates/*/Cargo.toml`
  (33 crates today), add the `CHANGELOG.md` section, tag `v<version>`
  (e.g. `v0.2.0+wgpu`) on the release commit, push branch + tag.

## Consequences

- `cargo publish --dry-run` accepts the `+wgpu` form (verified on
  `redox_math`, F13-04); registries that normalize build metadata lose the
  mark, in-repo artifacts keep it.
- Version bumps are one scripted sweep + tag; forgetting a crate is caught
  by review and by `scripts/gen_crates_doc.py`-adjacent checks failing on
  version mismatch in the lockfile.
- If the ash migration never happens, `+wgpu` simply remains the honest
  description of the stack at 1.0 — no policy change needed.
