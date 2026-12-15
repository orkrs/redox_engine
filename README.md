# RedOx Engine

RedOx is a Rust workspace of 33 crates (lockstep version `0.2.0+wgpu`, ADR 0024) for experiments with a data-oriented game runtime: a custom archetype ECS, a wgpu 30 forward renderer with virtual geometry, an egui editor, physics (rapier), audio (kira), animation, navigation, WASM scripting, a small UDP stack with prediction/replication, and game UI with localization. It is not a Unity or Unreal replacement, and it is not published to crates.io — the workspace is git-distributed (leaf crates are publish-ready bottom-up).

Checked 2026-12-15 on Linux x86_64, Rust 1.96.0 (MSRV 1.95), NVIDIA RTX 4060 Ti, with lavapipe as a software fallback. Windows coverage is a whole-workspace `x86_64-pc-windows-gnu` cross-check (green); macOS is not verified (owner decision, see `docs/KNOWN_LIMITS.md`).

<!-- tests-count: 2445 -->

## Build and run

```bash
cargo build --workspace
cargo test --workspace
cargo run -p redox_editor --release                 # editor
cargo run -p redox_core --example demo_game --release  # third-person collector demo
cargo run -p redox_core --example demo_skinned --release -- --golden crates/redox_core/tests/golden
```

Every crate also has a one-command runnable smoke (`hello_<crate>`); see [`crates/redox_core/examples/README.md`](crates/redox_core/examples/README.md) for the full example index, including `demo_nav` (click-to-move) and `demo_net` (prediction/replication/voice). Demos provide headless `--selftest` modes.

## Layout

| Area | Crates |
|---|---|
| Runtime core | `redox_core` (app loop, dispatcher), `redox_ecs`, `redox_math`, `redox_reflect` (+derive) |
| Rendering | `redox_render` (wgpu forward PBR, VSM shadows, SDF GI, virtual geometry), `redox_matgraph`, `redox_vfx` |
| World and content | `redox_scene`, `redox_asset`, `redox_cook`, `redox_physics`, `redox_nav` |
| People | `redox_anim`, `redox_audio`, `redox_voice`, `redox_input`, `redox_gameplay`, `redox_ui` |
| Networking and scripting | `redox_net`, `redox_script`, `redox_script_sdk` |
| Platform helpers | `redox_profile` (opt-in Tracy), `redox_log` (crash-tail log) |
| Editor | nine `redox_editor*` crates plus the `redox_editor` binary |

The generated crate table with roles and internal dependencies is in [`docs/CRATES.md`](docs/CRATES.md); [`PROJECT_MAP.md`](PROJECT_MAP.md) maps tasks to files.

## Status

- **Version:** `0.2.0+wgpu` on all 33 crates (lockstep, ADR 0024). The `+wgpu` mark records the current rendering stack; moving to native Vulkan (ash + gpu-allocator) is planned as a major version bump, not a silent swap.
- **CI:** 9 jobs in [`.github/workflows/ci.yml`](.github/workflows/ci.yml) — `engine`, `linux`, `editor-pipeline`, `golden-gpu` (manual), `msrv`, `miri`, `docs`, `script-sdk-wasm`, `deny`. A nightly criterion workflow tracks the benchmark trend (see `docs/BENCHMARKS.md`).
- **Tests:** the `tests-count` marker above tracks `#[test]` occurrences under `crates/` and is enforced by `scripts/gen_crates_doc.py --check`. GPU tests are mostly `#[ignore]`d and run manually or in the `golden-gpu` job.
- **Known gaps:** renderer compiler warnings remain (72 in `redox_render` alone at last check); the live limitations registry is [`docs/KNOWN_LIMITS.md`](docs/KNOWN_LIMITS.md). Hardware QA (live audio, CJK IME, gamepads) awaits the owner.

## Documentation

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — as-built architecture and frame-pass order
- [`docs/CRATES.md`](docs/CRATES.md) — generated workspace crate list
- [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md) — dated benchmark measurements
- [`docs/PROFILING.md`](docs/PROFILING.md) — Tracy and RenderDoc workflows
- [`docs/KNOWN_LIMITS.md`](docs/KNOWN_LIMITS.md) — open limitations only
- [`docs/NETWORKING.md`](docs/NETWORKING.md), [`docs/ASSETS.md`](docs/ASSETS.md), [`docs/SCRIPTING_GUIDE.md`](docs/SCRIPTING_GUIDE.md), [`docs/AUDIO_AUTHORING.md`](docs/AUDIO_AUTHORING.md), [`docs/EDITOR_PLUGINS.md`](docs/EDITOR_PLUGINS.md)
- [`docs/adr/`](docs/adr/) — architecture decision records

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for build/test/release rules. History of shipped work is in [`CHANGELOG.md`](CHANGELOG.md).
