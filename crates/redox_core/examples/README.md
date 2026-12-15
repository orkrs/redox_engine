# Examples

Every example runs with one command and exits cleanly headless or windowed.
Demos are quality-first showcases; hellos are per-crate smoke runs.

## Start here (15 minutes)

1. `cargo run -p redox_math --example hello_redox_math --release` — vectors/matrices in 5 lines of output.
2. `cargo run -p redox_ecs --example hello_redox_ecs --release` — spawn 100 entities, query-sum them.
3. `cargo run -p redox_core --example hello_redox_core --release` — a dispatcher frame without a window.
4. `cargo run -p redox_core --example demo_game --release` — the playable demo (WASD, collect coins).
5. `cargo run -p redox_core --example demo_skinned --release` — skinned rigs + IK; `--golden` is the visual regression gate.
6. Per-crate hellos below for whatever subsystem you came for; `docs/CRATES.md` has the role/dependency table.

## Demos

| Example | What it shows | Run |
|---|---|---|
| `demo_game` | Third-person coin collector: physics character controller, procedural-rig walk/idle animation, game-UI screens (EN/RU localisation, IME name field), persistent best time | `cargo run -p redox_core --example demo_game --release` (headless check: `-- --selftest`) |
| `demo_skinned` | Clip-driven skinned rigs + two-bone IK arm, VSM shadows, GTAO/bloom/TAA; `--screenshot`/`--golden` offscreen modes are the visual regression suite | `cargo run -p redox_core --example demo_skinned --release` |
| `demo_nav` | Click-to-move hero: navmesh avoidance (feet-space backend) + character controller + walk animation on one rig | `cargo run -p redox_core --example demo_nav --release` (headless: `-- --selftest`) |
| `demo_net` | Client prediction/reconciliation + snapshot interpolation over loopback; voice relay | `cargo run -p redox_core --example demo_net --release` (headless: `-- --selftest`, `-- --selftest-voice`) |

Windowed demos take **F9** for a RenderDoc capture when launched under
RenderDoc (see `docs/PROFILING.md`); **Esc** quits.

## Hello examples (one per crate)

Each prints a few lines demonstrating the crate's core surface and exits 0.
Run any of them with the command shown.

| Crate | Run | Shows |
|---|---|---|
| `redox_anim` | `cargo run -p redox_anim --example hello_redox_anim --release` | Animation stack — skeleton, clips, inertialization, two-bone IK. |
| `redox_asset` | `cargo run -p redox_asset --example hello_redox_asset --release` | Asset management subsystem for the RedOx Engine. |
| `redox_audio` | `cargo run -p redox_audio --example hello_redox_audio --release` | Audio subsystem for the RedOx Engine. |
| `redox_cook` | `cargo run -p redox_cook --example hello_redox_cook --release` | Library surface of the cook tool (CLI binary in `main.rs`). |
| `redox_core` | `cargo run -p redox_core --example hello_redox_core --release` | Core subsystem linking the window, engine time, and system dispatcher. |
| `redox_ecs` | `cargo run -p redox_ecs --example hello_redox_ecs --release` | The core ECS (Entity-Component System) module for RedOx Engine. |
| `redox_editor` | `cargo run -p redox_editor --example hello_redox_editor --release` | RedOx Studio editor binary: CLI entry point; the window loop lives in [`app`]. |
| `redox_editor_assets` | `cargo run -p redox_editor_assets --example hello_redox_editor_assets --release` | Asset services of RedOx Studio: GUID registry integration, the reference index of scene files, moves and deletes that keep references intact, the background import queue, and the diagnostics of opening an assets root. Egui-free: the browser and the panels live in `redox_editor_ui`. |
| `redox_editor_build` | `cargo run -p redox_editor_build --example hello_redox_editor_build --release` | Build profiles, dependency-aware cook and project validation for RedOx Studio (EDT-B8/C1). |
| `redox_editor_core` | `cargo run -p redox_editor_core --example hello_redox_editor_core --release` | RedOx Editor Core — non-visual business logic for RedOx Studio. |
| `redox_editor_debugger` | `cargo run -p redox_editor_debugger --example hello_redox_editor_debugger --release` | Play-in-editor, time travel and frame profiling of RedOx Studio. |
| `redox_editor_plugins` | `cargo run -p redox_editor_plugins --example hello_redox_editor_plugins --release` | In-process editor plugin host for RedOx Studio. |
| `redox_editor_scene` | `cargo run -p redox_editor_scene --example hello_redox_editor_scene --release` | Levels and world sessions of RedOx Studio: the open streaming world and its version-control status. |
| `redox_editor_ui` | `cargo run -p redox_editor_ui --example hello_redox_editor_ui --release` | RedOx Editor UI — egui_dock panels |
| `redox_editor_viewport` | `cargo run -p redox_editor_viewport --example hello_redox_editor_viewport --release` | Viewport of RedOx Studio: editor camera, gizmo, picking, scatter brush and the wgpu passes that draw the scene proxies. |
| `redox_gameplay` | `cargo run -p redox_gameplay --example hello_redox_gameplay --release` | Gameplay attributes/abilities/effects (GAS-lite, frozen by ADR 0019) + StateTree AI/game-flow. |
| `redox_input` | `cargo run -p redox_input --example hello_redox_input --release` | Input subsystem for the RedOx Engine. |
| `redox_log` | `cargo run -p redox_log --example hello_redox_log --release` | Crash-tail logging for RedOx (F12-03, ADR 0022): a `log`-crate facade with a memory-mapped ring of the last 1024 lines, a bounded drop-oldest queue drained by a writer thread into the run's log file, and a panic hook that preserves the ring so the next startup can recover it as `<stem>.previous-crash.log`. |
| `redox_matgraph` | `cargo run -p redox_matgraph --example hello_redox_matgraph --release` | Material graphs (MAT-02, extended by MAT-03): a node graph is checked, lowered to SSA IR, optimised and turned into WGSL for `material_surface_graph`. Pure Rust, no GPU dependency. |
| `redox_math` | `cargo run -p redox_math --example hello_redox_math --release` | Mathematical foundation for the RedOx Engine. |
| `redox_nav` | `cargo run -p redox_nav --example hello_redox_nav --release` | Navigation subsystem for the RedOx Engine: navmesh baking, pathfinding and avoidance. |
| `redox_net` | `cargo run -p redox_net --example hello_redox_net --release` | Networking foundation for the RedOx Engine: transport trait, authoritative server and client, reliable, unreliable and snapshot channels, message codec and a deterministic loopback wire. |
| `redox_physics` | `cargo run -p redox_physics --example hello_redox_physics --release` | Physics subsystem for the RedOx Engine based on rapier3d. |
| `redox_profile` | `cargo run -p redox_profile --example hello_redox_profile --release` | Opt-in Tracy profiling shim (F12-01, ADR 0021). |
| `redox_reflect` | `cargo run -p redox_reflect --example hello_redox_reflect --release` | Type reflection and RON snapshots for registered ECS components. |
| `redox_reflect_derive` | `cargo run -p redox_reflect_derive --example hello_redox_reflect_derive --release` | `#[derive(Reflect)]` for `redox_reflect`. |
| `redox_render` | `cargo run -p redox_render --example hello_redox_render --release` | Rendering subsystem for the RedOx Engine. |
| `redox_scene` | `cargo run -p redox_scene --example hello_redox_scene --release` | World data for streaming: the one-file-per-actor (OFPA) on-disk layout, the `WorldPartition` runtime streamer and deterministic procedural generation. |
| `redox_script` | `cargo run -p redox_script --example hello_redox_script --release` | WebAssembly scripting for the RedOx Engine (see `docs/PLAN_SCRIPTING.md`, ADR 0005/0006). |
| `redox_script_sdk` | `cargo run -p redox_script_sdk --example hello_redox_script_sdk --release` | SDK for WebAssembly gameplay scripts of the RedOx Engine (host API of `redox_script`, see `docs/SCRIPTING_GUIDE.md`). |
| `redox_ui` | `cargo run -p redox_ui --example hello_redox_ui --release` | UI subsystem for the RedOx Engine. |
| `redox_vfx` | `cargo run -p redox_vfx --example hello_redox_vfx --release` | GPU-upload-ready particle VFX (Uplift v2 Phase 8). |
| `redox_voice` | `cargo run -p redox_voice --example hello_redox_voice --release` | Voice over the network (F10-04): minimal libopus FFI (48 kHz mono VoIP, 20 ms frames), a jitter buffer with packet-loss concealment, and the `VoiceFrame` wire message. This crate is the one place allowed to link the system libopus and use `unsafe` FFI; `redox_net` stays `forbid(unsafe_code)`. |

Legacy examples (courier, foxrun, forest, dino_*, ragdoll_*, net_arena/net_chat,
audio_lab, skinned_demo) were removed in F14 (2026-12-15) and replaced by the
demos above; they remain in git history.
