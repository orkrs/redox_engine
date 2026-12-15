# Contributing

## Setup
- Rust: `rust-toolchain.toml` pins **1.96.0**; MSRV **1.95** is checked in the `msrv` CI job (`rust-version` in `Cargo.toml`).
- Linux and Windows are CI-tested (`.github/workflows/ci.yml`); macOS has no CI job yet (F13-02 skipped by owner decision, 2026-12-15 — windows-gnu cross-check of the whole workspace is green, macOS cross-check remains open).

## Continuous integration (GitHub Actions)

Workflow: [`.github/workflows/ci.yml`](.github/workflows/ci.yml) (EDT-C4).

| Job | When it runs | What it checks |
|---|---|---|
| **engine** | Every push / PR | `cargo fmt --check`, `clippy -D warnings`, `cargo test --workspace`, `scripts/check_file_sizes.py`, `scripts/gen_crates_doc.py --check` (toolchain from `rust-toolchain.toml`, `Swatinem/rust-cache`) |
| **editor-pipeline** | Disabled until EDT-B8/C1 merge (`if: false`) | `redox_cook validate` / `import` / `cook` on `sample_project` and broken validate on `sample_project_broken`; uploads `validate.json` / `cook_report.json` |
| **golden-gpu** | Manual only (`workflow_dispatch` + `run_golden`) | `scripts/ci_golden.ps1` (`demo_skinned --golden`); not required for PRs |
| **linux**, **script-sdk-wasm** | Same triggers as **engine** | Linux build/test job; WASM guest build (`hello_wasm`) for the script SDK |
| **msrv**, **miri**, **docs**, **deny** | Same triggers as **engine** | MSRV check, Miri subset, `cargo doc`, `cargo-deny` |

Red X on **engine** (or **msrv** / **docs** / **deny**): fix formatting, clippy, tests, `docs/CRATES.md`, file-size limits, or dependency policy before merging.

## Before every commit
```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python scripts/check_file_sizes.py
```
Rendering changes also need the golden frames:
```bash
cargo run --example demo_skinned -p redox_core -- --golden crates/redox_core/tests/golden
```
References are bit-exact only on the developer GPU; pass `--update-golden` after an *intentional* visual change.

## Style
- Files stay under 800 lines (`scripts/check_file_sizes.py`); split by responsibility.
- Every `unsafe` block carries a `// SAFETY:` comment (`clippy::undocumented_unsafe_blocks` is on in `redox_ecs`).
- No `unwrap()` on external input; return typed errors (`thiserror`) from library crates.
- Commits: `<type>: <description>` with types feat, fix, refactor, docs, test, chore, perf, ci.

## Architecture decisions
Record significant decisions in `docs/adr/` (copy the shape of an existing ADR).

## Release checklist (F13-04, v0.2.0+wgpu executed 2026-12-15)

Version policy: ADR 0024 (lockstep, `+wgpu` stack mark; the future
ash + gpu-allocator stack is a major bump).

- [x] All crate versions bumped together (`0.2.0+wgpu`, scripted sweep of
      `crates/*/Cargo.toml`) and internal dependencies carry matching version
      requirements, so bottom-up `cargo publish` is an execution step, not a
      manifest change.
- [x] `CHANGELOG.md` has a `## [0.2.0+wgpu]` section folded from
      `[Unreleased]` (phases 8–12);older entries remain under `[Unreleased]`.
- [x] `cargo publish --dry-run` executed: leaf crates with only external
      deps pass (`redox_math`, `redox_profile`, `redox_log` verified
      2026-12-15). Internal-dependency crates fail verification until their
      deps are actually published — the workspace is therefore still
      **git-distributed, not yet on crates.io**; publishing, when wanted,
      runs bottom-up in dependency order.
- [x] Platform verification recorded: whole-workspace `cargo check` for
      `x86_64-pc-windows-gnu` (DX12 code paths) green via a zig-cc cross
      toolchain; macOS/Metal verification skipped by owner decision
      (BENCHMARKS.md F13 note). Hardware runs (DX12/Metal) remain open.
- [x] Gates green at the release commit: workspace check, file-size gate,
      `gen_crates_doc --check`, localization gate, cargo-deny.
- [x] Git tag `v0.2.0+wgpu` on the release commit, pushed with the branch.
