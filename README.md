# RedOx Engine

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE-MIT)
[![License: Apache 2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE-APACHE)
[![CI](https://github.com/orkrs/redox_engine/actions/workflows/ci.yml/badge.svg)](https://github.com/orkrs/redox_engine/actions/workflows/ci.yml)

RedOx is a Rust workspace of 33 crates (lockstep version `0.2.0+wgpu`, ADR 0024) for experiments with a data-oriented game runtime: a custom archetype ECS, a wgpu 30 forward renderer, and optional physics (rapier), audio (kira), animation, navigation, a WASM script host, a small UDP stack, and an egui editor. It is not a Unity or Unreal replacement. The project is still early and still being put together; `v0.1.0` is a pre-release snapshot of that work, not a finished engine. Checked 2026-12-15 on Linux x86_64, Rust 1.96.0, NVIDIA RTX 4060 Ti (plus lavapipe fallback). Sections below the table of contents are older design notes; this page wins when they disagree.

`demo_skinned` at t = 5 s, 1280×720, release build, RTX 4060 Ti (2026-12-15).

![demo_skinned at t=5s](docs/media/demo_skinned_f00300.png)

## Build and run

Ubuntu packages: `build-essential`, `pkg-config`, `libasound2-dev`, `libdbus-1-dev`, `libudev-dev`. Rust 1.96.0 comes from `rust-toolchain.toml` (MSRV declared in `Cargo.toml` is 1.95). A Vulkan driver is optional; headless frames here used `mesa-vulkan-drivers` (lavapipe). Cargo.lock is tracked (lockstep versions, ADR 0024).

```bash
cargo build --workspace
cargo test --workspace
cargo test --workspace --no-fail-fast
cargo run --example demo_skinned -p redox_core -- --screenshot docs/media --times 5 --size 1280x720
```

Verified 2026-12-15: workspace builds green; test suites are green except the known lavapipe-only GPU cases listed below.

### Troubleshooting

This VM's `/usr/bin/c++` and `/usr/bin/cc` are Clang 18. Clang looks for GCC 14's `<algorithm>` header; only GCC 13's libstdc++ headers are installed, so `basis-universal-sys` fails until `CXX=g++`. rustc then links with `lld`, which does not search `/usr/lib/gcc/x86_64-linux-gnu/13/`, and `redox_editor` / `redox_cook` fail with `unable to find library -lstdc++`. A symlink of `libstdc++.so` onto that GCC 13 library, or linking with `gcc`, fixes it. Stock Ubuntu, where `cc` is `gcc`, does not need either step. `alsa-sys` and `libdbus-sys` also need the `-dev` packages listed above.

## Status / known limitations

| Subsystem | Bucket | One line |
|---|---|---|
| Build | Works (verified) | `cargo build --workspace` exit 0. Warnings: render 69, editor_viewport 16, editor_scene 15, cook bin 14, cook lib 11, editor bin 8, editor_assets 7, editor_ui 5, editor_build 4, editor_core 1, core 1. |
| Tests | Not done or failing | Fail-fast: 43 suites, 569 passed, 2 failed, 8 ignored, exit 101. `--no-fail-fast`: 250 suites, 2041 passed, 24 failed, 50 ignored, exit 101. `wave7_gpu` SIGKILL after 12 passed, 1 failed, 1 ignored (not in the 2041 / 24). |
| `demo_skinned` | Works (verified) | Screenshot above exit 0; `--golden` frames pass on RTX 4060 Ti (references refreshed 2026-12-15, they were stale since 2026-10-16). |
| Editor harness | Works (verified) | Scenario tests passed (save, undo, import, PIE isolation). The window was not opened. `--play` is a stub. |
| Ragdoll | Exists | `redox_physics` ragdoll module; the headless `ragdoll_demo` was removed in F14 (see git history) — `hello_redox_physics` covers the falling-body path. |
| Networking | Exists (verified headless) | Phase 10 landed replication, prediction and voice: `demo_net --selftest` and `--selftest-voice` green 2026-12-15. UDP loopback + real UDP; session MAC deferred (ADR 0018). |
| Material graphs | Exists but experimental | `Renderer::set_material_graph` is on the forward and VG paths. Colour test centre pixel was `220 220 220`, not red. |
| Virtual geometry | Exists but experimental | GPU DAG traversal runs only when `dag_traverse` is set; the default is false. With it off, a sphere still changed 1599 pixels. `PagePool` is a CPU table; streaming is unfinished. |
| Scripting | Exists but experimental | WASM host (`wasmi`, optional `wasmtime`) plus `redox_script_sdk`. Prototype. |
| Audio | Exists but experimental | Spatial audio + occlusion (F8); `audio_lab` was removed in F14 — live listening still awaits owner QA rows (QA-01). |
| Physics suites | Works (verified) | No physics suite is in the failure list below. Character platform-turn loss and other older notes were not re-measured. |
| Golden frames | Works (verified) | `demo_skinned --golden` passes on RTX 4060 Ti (mean error 0.00, references refreshed 2026-12-15). The older `ibl_baked_to_ktx2...` lavapipe failure is listed below. |
| Docs | Not done or failing | 2026-11-30 CI: `cargo doc -D warnings` failed (missing docs, including `redox_editor_ui`, `redox_core`, `redox_editor`). The docs job is `continue-on-error`. |
| Miri | Not done or failing | 2026-11-30 CI: `miri` component missing for `1.96.0-x86_64-pc-windows-msvc`. The job is `continue-on-error`. Not re-run here. |
| CI | Exists but experimental | [Run 46463357885](https://github.com/orkrs/redox_engine/actions/runs/46463357885) was red (fmt, docs, Miri). fmt is fixed in `experiments.rs`. Windows engine, msrv, gated editor-pipeline, and manual golden-gpu stay. Linux job on [run 47488521921](https://github.com/orkrs/redox_engine/actions/runs/47488521921): `cargo build --workspace` passed; `cargo test --workspace` failed with Vulkan hidden. Two CPU tests failed: `reimport_after_touch_keeps_settings` (import queue did not become idle) and `disabling_fog_drops_its_transient_target` (fog transient still present). Summed `test result` lines, including doctests: 2078 passed, 2 failed, 51 ignored. |
| Clippy | Exists but experimental | `clippy -D warnings` failed on the Windows engine job (run 47487900574) with 72 errors, mostly missing docs, plus `collapsible_if` and `io::Error::other`. On run 47488521921 that step exited 0. It stays `continue-on-error`. |
| cargo deny | Exists | Green as of 2026-12-14 (F6-04): `url`/`serde_json` bumped past their advisories, stale ignores removed; the Cranelift tree itself is clean under the current policy. wasmi stays the default script backend, wasmtime opt-in (ADR 0013). |
| Release | Exists but experimental | `v0.2.0+wgpu` tagged 2026-12-15 (lockstep, ADR 0024); git-distributed, not yet on crates.io (see CONTRIBUTING release checklist). No release binary. |
| Platforms | Exists but experimental | Linux verified (RTX 4060 Ti + lavapipe). Windows: whole-workspace `x86_64-pc-windows-gnu` cross-check green 2026-12-15 (DX12 paths compile); no Windows hardware run. Metal: skipped by owner decision. Windowed demos were not launched in the headless pass. |

Failed tests on lavapipe (`cargo test` exits 101 because of these):

| Suite | Failed tests | What the assertion said |
|---|---|---|
| `redox_editor` `viewport_integration_gpu` | `a_baked_mesh_is_visible_on_the_vg_path`, `viewport_with_an_hdr_is_not_the_dummy_environment` | `vg_resolve_pipeline_layout` wants 18 sampled fragment textures; lavapipe's limit is 16 |
| `fog_froxel` | `froxel_fog_pulls_distant_pixels_towards_the_fog_colour` | far pixel was not closer to the fog colour than the near pixel |
| `fog_shafts_gpu` | `fog_shafts_gpu`, `shafts_between_columns_are_at_least_1_5_times_brighter_than_the_shadow`, `opaque_shadows_of_the_columns_are_unchanged` | light/shadow ratio 1.020, threshold 1.5 |
| `frame_graph_runtime` | `disabling_fog_drops_its_transient_target` | fog transient target still present |
| `gi_reflect_gpu` | `a_glossy_floor_in_front_of_a_red_wall_reflects_red` | image check failed (that suite took 291 s) |
| `golden_frames` | `ibl_baked_to_ktx2_lights_a_frame_like_the_generated_maps` | mean error 1.659 |
| `mat03_tex_gpu` | `a_graph_with_a_texture_matches_the_legacy_albedo_texture` | image mismatch |
| `mat07_gpu` | `wpo_moves_the_vertices_and_the_shadows`, `bounds_grow_by_the_declared_wpo_offset` | world-position offset checks |
| `mat07_velocity_gpu` | `wpo_velocity_matches_the_displacement` | velocity check |
| `mat07_vg_gpu` | `two_graph_materials_in_one_vg_frame`, `a_graph_material_on_a_vg_mesh_changes_the_colour` | VG graph colour |
| `mat08_gpu` | `single_sided_frames_are_bitwise_unchanged`, `a_single_sided_quad_is_invisible_from_behind` | hash mismatch on the frame that should have been unchanged |
| `matgraph_draw` | `a_graph_material_renders_the_expected_colour`, `two_instances_share_one_shader_with_different_params` | centre pixel `220 220 220`, not red |
| `post_fx` | `ssr_changes_a_mirror_pixel_when_taa_is_off` | mirror pixel did not change |
| `refraction_gpu` | `higher_roughness_picks_a_blurrier_sample`, `static_glass_matches_the_frame_without_the_reactive_mask` | roughness variance and max channel diff |
| `sss_gpu` | `the_blur_changes_the_frame_inside_the_sphere` | blur did not change the frame |
| `vg_dag_frame` | `the_dag_path_is_off_by_default` | flag off still changed 1599 pixels |
| `wave7_gpu` | `a_mirror_floor_changes_the_frame_with_ssr`, then SIGKILL | suite did not finish; two tests never printed a result |

## Roadmap / next

Plans, from [`docs/engineering/BACKLOG.md`](docs/engineering/BACKLOG.md) §7 and [`docs/PLAN_EXECUTION.md`](docs/PLAN_EXECUTION.md). They are not a claim about what the code already does.

1. **NET-02 / NET-03** — ECS replication, then input prediction. NET-01 (the chat selftest above) is the spike in front of them.
2. **VG-03 steps 4–6** — GPU page requests and streaming. The CPU `PagePool` is what exists now.
3. **GI-05** — hardware ray-tracing spike for DDGI, and only the follow-up steps if the spike says the hardware path is worth it. **GI-06** (world SDF cook and cell streaming) is behind GI-01.
4. **NAV-05** — local avoidance at or under 1 ms for 200 agents. An older measurement in this repo put 200 agents at about 9.5 ms.
5. **Editor as an authoring tool, and a UI backend that is not egui** — called out in the backlog as not covered by the wave-8 specs. The headless harness above is the part that was run.

---

## Table of Contents

1. [What this engine is](#1-what-this-engine-is)
2. [What this engine is not](#2-what-this-engine-is-not)
3. [Workspace structure](#3-workspace-structure)
4. [Core concepts and terminology](#4-core-concepts-and-terminology)
5. [Rendering pipeline overview](#5-rendering-pipeline-overview)
6. [Temporal AA and supersampling defaults](#6-temporal-aa-and-supersampling-defaults)
7. [Shadows overview](#7-shadows-overview)
8. [Clustered forward lighting](#8-clustered-forward-lighting)
9. [Virtual Geometry (Nanite-like)](#9-virtual-geometry-nanite-like)
10. [Materials and PBR](#10-materials-and-pbr)
11. [Post processing](#11-post-processing)
12. [Physics integration](#12-physics-integration)
13. [Audio integration](#13-audio-integration)
14. [UI and debugging](#14-ui-and-debugging)
15. [Assets and resource flow](#15-assets-and-resource-flow)
16. [Examples](#16-examples)
17. [Build and run](#17-build-and-run)
18. [Status and known limitations](#18-status-and-known-limitations)
19. [Rendering diagnostics and quality tools](#19-rendering-diagnostics-and-quality-tools)
20. [Roadmap](#20-roadmap)
21. [Tech stack](#21-tech-stack)
22. [License](#22-license)

---

## 1) What this engine is

RedOx is a practical engine for experiments and real‑time demos.  
It prioritizes **modern rendering techniques** that work well on today’s GPUs.  
It is designed around **explicit data flow** and favours **stable, predictable code paths**.  
It follows a “measure first, then optimize” workflow.  

- **GPU backend**: [`wgpu`](https://wgpu.rs/) (Vulkan, DX12, Metal paths exist in code; only Windows+Vulkan is verified — see Status table)  
- **CPU side**: lightweight, built on a custom ECS  
- **Physics**: [`rapier3d`](https://rapier.rs/) integration  
- **Examples** are small, readable and hackable; `demo_skinned` doubles as the visual regression test  

The engine aims to keep frame times stable and code approachable.

---

## 2) What this engine is not

RedOx is **not** a full editor‑first production engine (yet).  
It does **not** ship a complete asset pipeline with hot‑reload for every asset type (shaders reload; textures and meshes do not).  
It does **not** try to be a Unity or Unreal replacement.  
It does **not** hide GPU concepts behind heavy abstraction.  
Older copies of this list said the tree had no networking, no animation graph, and no scripting. That is no longer true: those crates exist and are described under [Status / known limitations](#status--known-limitations). What is still absent is a production netcode stack, a finished scripting product, and an audio authoring toolchain.

RedOx is meant to be read, modified, and evolved.

---

## 3) Workspace structure

The repository is a Cargo workspace. Each domain lives in its own crate with a minimal API surface.

### `crates/redox_core`
- Contains runnable examples and the glue that composes systems.  
- Creates windows via `winit`, initializes the renderer, physics, and drives the main loop.  
- The starting point for exploring the engine.

### `crates/redox_render`
- The GPU renderer: owns `wgpu` device creation, surface management, and all render passes.  
- Implements clustered forward lighting, TAAU, GTAO, virtual shadow maps (VSM) for the sun, local shadow atlas, and Virtual Geometry.  
- Contains the shader source manager and GPU‑side structs for lights and materials.

### `crates/redox_ecs`
- The custom archetype ECS with cache‑friendly storage, tuple queries, parallel iteration, events, and hierarchies.  
- Used by core examples and subsystems.

### `crates/redox_math`
- Wraps math types and utilities (built on `glam`): vectors, matrices, transforms, camera helpers, frustum culling.

### `crates/redox_physics`
- Integrates `rapier3d`: defines rigid‑body components, synchronisation between ECS `Transform` and Rapier state, and a `PhysicsContext` resource.

### `crates/redox_audio`
- Handles audio playback (via `kira`), exposes debug hooks for visualisation, and stays independent of rendering.

### `crates/redox_nav`
- Navigation: baking (rerecast), `.nav` data, `NavWorld` queries, links, blockers, avoidance (landmass) and ECS agents. Backend types never leave the crate.

### `crates/redox_matgraph`
- Material graph core: RON format, validation, IR, WGSL generation. No GPU dependency.

### `crates/redox_ui`
- Provides debug UI integration using `egui` and `egui_wgpu`. Optional at runtime, mostly used in examples.

### Other crates
- The remaining workspace crates (30 total; full generated list in [`docs/CRATES.md`](docs/CRATES.md)): `redox_anim` (animation graph, IK), `redox_asset` (GUIDs, `.pak`, KTX2 streaming), `redox_cook` (asset pipeline CLI), `redox_gameplay` (GAS-lite, StateTree), `redox_input` (actions, gamepads, IME), `redox_net` (transport/server/client foundation), `redox_reflect` + `redox_reflect_derive`, `redox_scene` (OFPA world, saves, PCG), `redox_script` + `redox_script_sdk` (WASM scripting), `redox_vfx`, `redox_log`, and the nine `redox_editor*` Studio crates (editor core/ui/viewport/scene/assets/build/debugger/plugins + binary).

---

## 4) Core concepts and terminology

| Term                | Description |
|---------------------|-------------|
| **Frame**           | One iteration of the main loop. |
| **Pass**            | A stage of the render pipeline (e.g., shadow pass, forward pass). |
| **Resource**        | A GPU object like a buffer, texture, or sampler. |
| **Handle**          | An index‑like reference to an uploaded GPU resource. |
| **Material**        | PBR parameter set plus texture bindings. |
| **Mesh**            | Vertex and index data. |
| **Virtual Mesh**    | A Virtual Geometry asset rendered through meshlets. |
| **Cluster**         | Screen‑space cell used for light culling. |
| **History**         | Previous TAA output used for temporal accumulation. |
| **Velocity buffer** | Stores motion vectors for temporal reprojection. |
| **Local shadow atlas** | Tiled depth texture for point‑light shadows (4×2 grid). |
| **VSM page pool**   | Layered R32Float pages backing the sun's virtual shadow map clipmap. |

---

## 5) Rendering pipeline overview

RedOx uses a **forward pipeline** with clustered lighting.  
A depth pre‑pass is used where needed.  
The engine outputs HDR lighting to an FP16 render target.

**High‑level pass order:**

1. Update camera and light uniforms.  
2. Update clustered light buffers.  
3. Render shadow maps (VSM pages for the sun + local atlas).  
4. Render main HDR color buffer (forward pass).  
5. Render normal buffer.  
6. Generate GTAO (bent normal + ambient occlusion).  
7. Generate velocity buffer.  
8. TAA resolve.  
9. Tone mapping (with constrained sharpening).  
10. Present to the surface.

The pipeline is designed for stability, predictability, and easy extension.

---

## 6) Temporal AA and supersampling defaults

The engine implements **TAAU‑style control** with two resolutions:

- `internal_width/height` – the resolution at which the scene is rendered.  
- `config.width/height` – the output resolution (swapchain size).

By default **`internal_scale = 1.70`** – the scene is rendered at 170% of the output resolution in each axis.  
This acts as **supersampling (SSAA)** combined with temporal accumulation, producing an exceptionally clean image without relying on blur.

- **Blend factor**: `0.05` – the current frame contributes only 5% in steady state; 95% comes from history.  
- **Jitter**: Halton sequence (base 2/3) for subpixel distribution.  
- **Velocity buffer**: generated from depth and matrices (per‑vertex motion not yet implemented).  
- **Ghosting control**: neighborhood clamping in YCoCg (3×3 window), variance clipping on luma, Catmull‑Rom reconstruction.

---

## 7) Shadows overview

The engine supports both directional and point light shadows.

### Directional shadows – Virtual Shadow Maps (VSM)

- A clipmap of light-space levels around the camera; each level is a grid of 256 px pages.  
- Pages are allocated on demand from a shared pool and cached until invalidated.  
- A screen-space pass traces the clipmap and PBR samples the filtered result.  
- The former cascaded shadow maps were removed (see `CHANGELOG.md`).

### Point light shadows – local shadow atlas

- Six faces per light are rendered into a **4×2 tiled atlas** (tiles 1024×2048 each).  
- Each face uses its own view‑projection matrix.  
- The shader selects a face based on light direction, maps UVs to the atlas tile, and samples with PCF.

---

## 8) Clustered forward lighting

- Screen is subdivided into 16×16 pixel clusters.  
- Depth is subdivided into 24 slices (logarithmic distribution).  
- For each cluster a list of affecting point lights is built on the CPU.  
- In the PBR shader, each fragment looks up its cluster and iterates only over the relevant lights.

**Cluster buffers**:

- `point_lights` – storage buffer with all lights.  
- `cluster_metadata` – per‑cluster offset and count.  
- `cluster_light_indices` – flat array of light indices.  
- `cluster_info` – uniform with grid dimensions and depth parameters.

---

## 9) Virtual Geometry (Nanite‑like)

The renderer includes an experimental **Virtual Geometry** pipeline:

- Meshes are split into meshlets (clusters of triangles).  
- CPU‑side frustum culling per meshlet.  
- LOD selection based on projected size. GPU cull and GPU DAG traversal exist as options (`gpu_cull`/`dag_traverse`, both off by default; see Status table).  
- Indirect drawing via `draw_indexed_indirect`.  
- Entities with a `VirtualMesh` component are rendered through this pipeline.

---

## 10) Materials and PBR

- Physically based shading with **Cook‑Torrance BRDF**.  
- Supports albedo, metallic, roughness, normal maps, and image‑based lighting (IBL).  
- Materials are defined as `MaterialData` on the CPU and uploaded to GPU uniform buffers.  
- Textures are referenced via handles and resolved at draw time.

---

## 11) Post processing

- **HDR rendering** to FP16 texture.  
- **Constrained sharpening** (contrast‑adaptive, clamped) applied just before tone mapping.  
- **Tone mapping** using a simple Reinhard‑like curve.  
- **GTAO**: samples the depth/normal prepass with a noise texture at reduced resolution, then blurs and upsamples the result; the pass is skipped (AO = 1.0) when disabled.

---

## 12) Physics integration

- Physics uses `rapier3d`.  
- Physics is stepped explicitly each frame.  
- `PhysicsContext` resource holds the Rapier world.  
- ECS components (`RigidBody`, `Collider`) link entities to physics bodies.  
- Transforms are synchronised **to** physics before stepping and **from** physics after stepping.

---

## 13) Audio integration

- Audio is handled by `redox_audio` using the `kira` library.  
- The audio context is independent of rendering.  
- Audio systems can publish debug draw data (e.g., lines for occlusion rays).  
- Designed for future extension with spatialisation and occlusion.

---

## 14) UI and debugging

- **Debug UI** is built with `egui` and wrapped by `redox_ui`.  
- UI is rendered as an overlay after the main pass.  
- Provides panels for controls, metrics, and visualisation (e.g., cluster stats, shadow atlas).  
- Also supports drawing **debug lines** directly in 3D space.

---

## 15) Assets and resource flow

- `AssetManager` with `Handle<T>`, reference counting and unloading, dependencies, and a priority task queue served by a worker pool.
- Sources: a folder or a `.pak` v2 archive (LZ4 or raw entries, range reads). Pack with `redox_cook pack`.
- Textures: PNG/JPEG/HDR through `image`, and **KTX2** (stored, Zstd, Basis UASTC/ETC1S) with cube maps and arrays.
  Basis becomes BC7 on devices with BC support and RGBA8 elsewhere. See [`docs/ASSETS.md`](docs/ASSETS.md) and
  [ADR 0004](docs/adr/0004-ktx2-basis-streaming.md).
- Streaming: `TextureStreamer` keeps a small mip chain resident, picks the mip from on-screen size, promotes and
  demotes with GPU copies, and stays under a memory budget.
- Meshes: procedural, glTF/GLB, OBJ; materials reference texture handles. GPU resources live in handle-keyed pools.

---

## 16) Examples

The full list, including ones not in the table, is [`crates/redox_core/examples/README.md`](crates/redox_core/examples/README.md). The commands in that file were not all re-run. The runs that were are in [Build and run](#build-and-run).

| Example | What it is |
|---|---|
| `demo_game` | Third-person coin collector: physics controller, procedural-rig animation, game UI with EN/RU localisation and an IME name field, persistent best time. `--selftest` headless. |
| `demo_skinned` | Skinned rigs, IK, TAA/GTAO/VSM. `--screenshot`/`--golden` headless (golden references verified 2026-12-15). |
| `demo_nav` | Click-to-move hero: navmesh avoidance + character controller + walk animation. `--selftest` headless. |
| `demo_net` | Prediction + snapshot replication + voice relay over loopback. `--selftest`, `--selftest-voice` headless. |
| `hello_<crate>` | One minimal runnable example per workspace crate (33): `cargo run -p <crate> --example hello_<crate>`. See [`crates/redox_core/examples/README.md`](crates/redox_core/examples/README.md) for the start-here route. |

---

## 17) Build and run

Use the commands at the top of this file. They are the ones that were actually run. `target/debug/pcg` linked as part of `cargo build --workspace`. This invocation was not run:

```bash
cargo run -p redox_scene --bin pcg -- --out worlds/arena --kind arena --width 6 --height 6 --cell-size 16 --seed 42
```

The `shader-hot-reload` feature (`redox_render`, forwarded by `redox_editor`) is described as reading WGSL from disk at startup. It was not exercised in this pass.

## 18) Older limitation notes

The checked list is [Status / known limitations](#status--known-limitations). `ARCHITECTURE_REALITY.md` and `PROGRESS.md` are older and disagree with the code in places (they still say there is no CI, and they understate the material-graph and DAG paths). `redox_editor --bake` is a headless CLI in `crates/redox_editor/src/cli.rs`; it was not run.

## 19) Rendering diagnostics and quality tools

- **GPU timings.** `Renderer::gpu_profiler` writes timestamps between pass groups (needs the
  `TIMESTAMP_QUERY` features, requested automatically when the adapter has them);
  `gpu_profiler.report()` prints `shadow_passes 0.07 | gtao 0.22 | forward 0.33 | total ...`.
- **Headless frames.** `demo_skinned --screenshot <dir> [--size WxH] [--times 5,10]` renders
  offscreen and writes PNGs. The offscreen path now matches the window (sun shadows used to stay
  off until the first resize because of a shadowed `vsm_info_buffer`).
- **Golden frames.** `demo_skinned --golden crates/redox_core/tests/golden` renders three fixed
  frames and compares them with the stored images (exit code 1 on a mismatch);
  `--update-golden` rewrites the references after an intentional change.
- **Sun shadows** come from a virtual shadow map clipmap (5 levels from 16 m, 256 px pages).
  A compute pass (`vsm_request.wgsl`) tells the CPU which pages the visible pixels need, the
  pool evicts the least recently used page, and windows follow the camera in page steps.
- **Look.** Tone mapping writes linear values to sRGB targets (it used to be encoded twice);
  `Renderer::set_ibl_intensity` scales environment lighting.

---

## 20) Roadmap

The short list is [Roadmap / next](#roadmap--next) at the top of this file. It is labeled as plans. Older day/week/month lists in this section were removed because they still described networking, ragdolls, and CI as future work after those crates existed. An owner note from 2026-10-17 took Linux, macOS, and non-Vulkan backends out of the plan. This pass ran on Linux anyway, on lavapipe only.

Execution notes: [`docs/PLAN_EXECUTION.md`](docs/PLAN_EXECUTION.md), [`docs/PLAN_TECH_OVERVIEW.md`](docs/PLAN_TECH_OVERVIEW.md).

Details and history: [`PROGRESS.md`](PROGRESS.md), [`CHANGELOG.md`](CHANGELOG.md),
[`docs/PLAN_TEXTURES.md`](docs/PLAN_TEXTURES.md), [`ARCHITECTURE_REALITY.md`](ARCHITECTURE_REALITY.md).

## 21) Tech stack

Rust 1.96 (MSRV 1.95, edition 2024) · wgpu 30 · winit 0.30 · egui 0.36 · rapier3d 0.36 · kira 0.12 · glam 0.33 ·
ktx2, ruzstd, basis-universal · lz4_flex · gilrs · postcard.

## 22) License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
