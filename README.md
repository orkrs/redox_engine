# RedOx Engine

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE-MIT)
[![License: Apache 2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE-APACHE)
[![CI](https://github.com/orkrs/redox_engine/actions/workflows/ci.yml/badge.svg)](https://github.com/orkrs/redox_engine/actions/workflows/ci.yml)

RedOx is a Rust workspace (30 crates, each `version` `0.1.0`) that experiments with a data-oriented game runtime: a custom archetype ECS, a wgpu 30 forward renderer, and optional physics (rapier), audio (kira), animation, navigation, a WASM script host, a small UDP net stack, and an egui editor. It is a work in progress. It is not a Unity or Unreal replacement, and nothing has been tagged or published.

The sections under the table of contents are design notes. Where they disagree with this page, this page is the one checked on **2026-12-05** (Linux x86_64, Rust 1.96.0, Mesa lavapipe 25.2.8, no physical GPU).

## Build and run

Prerequisites found on this machine:

- **Rust 1.96.0**, pinned by `rust-toolchain.toml`. `Cargo.toml` declares MSRV 1.95. That MSRV was not rebuilt here. The old Windows `msrv` job (`cargo check --workspace` on 1.95) was green on 2026-11-30.
- **A C++ compiler that can see libstdc++.** `basis-universal-sys` compiles Basis Universal. Here `/usr/bin/c++` is Clang 18 and fails with `fatal error: 'algorithm' file not found` because it looks for GCC 14 headers while only GCC 13's headers are installed. `g++` 13 compiles that file. Set `CXX=g++`.
- **A linker that finds `libstdc++`.** `/usr/bin/cc` is also Clang, and rustc drives it with `lld`. The link of `redox_editor` and `redox_cook` failed with `rust-lld: unable to find library -lstdc++`. The unversioned library is `/usr/lib/gcc/x86_64-linux-gnu/13/libstdc++.so`, not on lld's default path. Pointing `libstdc++.so` at that file (or linking with `gcc`) fixed it. A normal Ubuntu where `cc` is `gcc` does not need this.
- **pkg-config libraries:** `libasound2-dev` (`alsa-sys`), `libdbus-1-dev` (`libdbus-sys`), `libudev-dev` (`libudev-sys`). `pkg-config` itself.
- **No `Cargo.lock` in git** (it is in `.gitignore`). Every build resolves crates.io again.
- **Vulkan, only if you want pixels.** Headless frames used `mesa-vulkan-drivers` (lavapipe) and `VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json`. No window and no `/dev/dri` device.

```bash
export CXX=g++
export CC=gcc
cargo build --workspace
cargo test --workspace                  # fail-fast; stops at the first bad suite
cargo test --workspace --no-fail-fast   # full count, still exit 101 today
```

`cargo build --workspace` **exit 0** (`Finished dev profile [optimized + debuginfo]`). It is not warning-free. The successful log reported: `redox_render` lib 69, `redox_editor_viewport` 16, `redox_editor_scene` 15, `redox_cook` bin 14, `redox_cook` lib 11, `redox_editor` bin 8, `redox_editor_assets` 7, `redox_editor_ui` 5, `redox_editor_build` 4, `redox_editor_core` 1, `redox_core` 1.

`cargo test --workspace` **exit 101**. Cargo's default fail-fast stopped at `-p redox_editor --test viewport_integration_gpu`. Up to that point: **43 suites, 569 passed, 2 failed, 8 ignored**.

`cargo test --workspace --no-fail-fast` **exit 101**. Suites that printed `test result`: **250 suites, 2041 passed, 24 failed, 50 ignored, 0 measured**. One more binary, `redox_render` `wave7_gpu`, was **SIGKILL**'d (signal 9) before it printed a result. Before the kill it had shown 12 passed, 1 failed (`a_mirror_floor_changes_the_frame_with_ssr`), 1 ignored. Those are not inside the 2041 / 24.

Debug binaries are large because of debuginfo: `redox_editor` about 875 MB, `redox_cook` about 535 MB. A release build (`lto = "thin"`, `codegen-units = 1`) was not produced.

Headless runs of the debug binaries, same day:

| Command | Result |
|---|---|
| `target/debug/examples/ragdoll_demo` | exit 0. A 15-bone figure came to rest (`hips` at y = 0.06 m). |
| `target/debug/examples/net_chat --selftest` | exit 0. "20 messages relayed to 2 clients" on 127.0.0.1. |
| `target/debug/examples/audio_lab --selftest` | exit 0. ALSA logged that there is no sound card. The selftest does not play audio. |
| `skinned_demo --screenshot docs/media --times 5 --size 1280x720` with lavapipe | exit 0. One PNG. The frame's own GPU timer reported `total 199.16 ms` (software Vulkan). |

```bash
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json
export WGPU_BACKEND=vulkan
cargo run --example skinned_demo -p redox_core -- --screenshot docs/media --times 5 --size 1280x720
```

Windowed examples (`courier`, `dino_runner`, the editor window) were not launched. `cargo fmt`, `cargo clippy -D warnings`, `cargo doc -D warnings`, and `cargo deny` were not re-run in this pass. `cargo fmt -p redox_core -- --check` failed only in `crates/redox_core/examples/courier/experiments.rs`; that file is rustfmt'd here.

## Screenshot

`skinned_demo`, animation time 5 s, 1280×720, debug build, lavapipe. This is not a golden-frame comparison. `redox_render` `golden_frames` failed on the same adapter (`ibl_ktx2.png` mean error 1.659).

![skinned_demo at t=5s on lavapipe](docs/media/skinned_demo_f00300.png)

## Status / known limitations

Checked in this tree, not copied from older notes.

**What ran and passed**

- The workspace debug build, after the C++ and linker fixes above.
- CPU-side tests through the fail-fast cut, including the editor scenario harness (project and scene round-trip, undo, asset rename, PIE isolation, crash recovery). That harness saves and undoes without a window, so the editor core is past "viewer only". The windowed editor was not started. `--play` is still described in code as a headless stub.
- `ragdoll_demo`, `net_chat --selftest`, `audio_lab --selftest`, and one `skinned_demo` offscreen frame.

**In the code, not production-ready**

- **Networking exists.** `redox_net` has a loopback wire and `UdpTransport`. `redox_core::NetPlugin` polls it. `net_chat` is an unencrypted relay and its selftest passed. There is no gameplay replication, no login, and ADR 0008 is still a proposal. Do not treat this as a game netcode stack.
- **Material graphs are wired into the renderer, and the GPU checks did not pass here.** `Renderer::set_material_graph` binds a graph to a material slot; the forward path and the virtual-geometry path read that binding. The default materials are not graphs. On lavapipe, `a_graph_material_renders_the_expected_colour` expected a red centre pixel and got `220 220 220`. Other graph, world-position-offset, refraction, and SSR image tests failed too (list below).
- **Virtual geometry GPU traversal exists and is off by default** (`VGConfig.dag_traverse` starts `false`). The frame calls `record_dag_traverse` only when the flag is on and a DAG instance exists. `PagePool` is a CPU slot table. Streaming is not a finished product. `the_dag_path_is_off_by_default` failed on lavapipe: with the flag off, a DAG sphere still changed 1599 pixels.
- **Scripting is a prototype.** `redox_script` hosts WASM (`wasmi`, optional `wasmtime`) with fuel, a memory cap, and a small host API. `redox_script_sdk` is a separate crate. This is not a game scripting product.
- **CI exists and the workflow on `main` is red.** Run [46463357885](https://github.com/orkrs/redox_engine/actions/runs/46463357885) (2026-11-30, `windows-latest`): `engine` failed `cargo fmt --check` (the same `experiments.rs` diff), `docs` failed `cargo doc -D warnings` (missing docs; `redox_editor_ui`, `redox_core`, and `redox_editor` did not document; the log shows on the order of 100 missing-docs warnings, including 69 from `redox_render`), `miri` failed because the `miri` component was not available for `1.96.0-x86_64-pc-windows-msvc`. `deny` and `msrv` succeeded. `editor-pipeline` is `if: false`. `golden-gpu` runs only on manual dispatch. This change replaces that file with a Linux `cargo build` + `cargo test --no-fail-fast` job. The job does **not** install a Vulkan driver and sets `VK_DRIVER_FILES` to a missing path so GPU tests skip. That skip was checked on one test (`matgraph_draw` `a_graph_material_renders_the_expected_colour` printed `no GPU adapter, skipping` and passed). The other 249 suites were not re-run without an adapter. The job does not cover the lavapipe failures below. `cargo doc` and Miri are not in it. The workflow has not been observed on a GitHub runner yet.

**Tests that failed on lavapipe** (do not ignore these; they are why `cargo test` exits 101)

| Suite | Failed tests | What the assertion said |
|---|---|---|
| `redox_editor` `viewport_integration_gpu` | `a_baked_mesh_is_visible_on_the_vg_path`, `viewport_with_an_hdr_is_not_the_dummy_environment` | wgpu: `vg_resolve_pipeline_layout` wants 18 sampled textures in the fragment stage; lavapipe's limit is 16 |
| `fog_froxel` | `froxel_fog_pulls_distant_pixels_towards_the_fog_colour` | far pixel was not closer to the fog colour than the near pixel |
| `fog_shafts_gpu` | `fog_shafts_gpu`, `shafts_between_columns_are_at_least_1_5_times_brighter_than_the_shadow`, `opaque_shadows_of_the_columns_are_unchanged` | light/shadow ratio 1.020, threshold 1.5 |
| `frame_graph_runtime` | `disabling_fog_drops_its_transient_target` | fog transient target still present |
| `gi_reflect_gpu` | `a_glossy_floor_in_front_of_a_red_wall_reflects_red` | image check failed (the run took 291 s) |
| `golden_frames` | `ibl_baked_to_ktx2_lights_a_frame_like_the_generated_maps` | mean error 1.659 against the stored frame |
| `mat03_tex_gpu` | `a_graph_with_a_texture_matches_the_legacy_albedo_texture` | image mismatch |
| `mat07_gpu` | `wpo_moves_the_vertices_and_the_shadows`, `bounds_grow_by_the_declared_wpo_offset` | world-position offset checks |
| `mat07_velocity_gpu` | `wpo_velocity_matches_the_displacement` | velocity check |
| `mat07_vg_gpu` | `two_graph_materials_in_one_vg_frame`, `a_graph_material_on_a_vg_mesh_changes_the_colour` | VG graph colour |
| `mat08_gpu` | `single_sided_frames_are_bitwise_unchanged`, `a_single_sided_quad_is_invisible_from_behind` | hash mismatch on the "unchanged" frame |
| `matgraph_draw` | `a_graph_material_renders_the_expected_colour`, `two_instances_share_one_shader_with_different_params` | centre pixel `220 220 220`, not red |
| `post_fx` | `ssr_changes_a_mirror_pixel_when_taa_is_off` | mirror pixel did not change |
| `refraction_gpu` | `higher_roughness_picks_a_blurrier_sample`, `static_glass_matches_the_frame_without_the_reactive_mask` | roughness variance and max channel diff |
| `sss_gpu` | `the_blur_changes_the_frame_inside_the_sphere` | blur did not change the frame |
| `vg_dag_frame` | `the_dag_path_is_off_by_default` | flag off still changed 1599 pixels |
| `wave7_gpu` | `a_mirror_floor_changes_the_frame_with_ssr`, then **SIGKILL** | suite did not finish; two tests never printed a result |

50 tests are `#[ignore]` (benchmarks, missing-GPU skips inside already-ignored cases, and cases marked as known limits). Ignored tests were not run.

**Platforms.** This session is Linux x86_64 + lavapipe only. Windows, DX12, and Metal were not run. Older notes that say "verified on Windows + Vulkan only" describe an earlier machine, not this one.

**Not claimed.** `cargo clippy -D warnings`, `cargo doc -D warnings`, Miri, `cargo deny`, golden frames, a release binary, and any windowed demo. `forest` needs `assets/forest/` glTF files, which are gitignored. There is no git tag and no GitHub release. Crate versions are already `0.1.0`; suggested notes are in `CHANGELOG.md` and the pull request. Tag `v0.1.0` only after this lands on `main`.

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

- **GPU backend**: [`wgpu`](https://wgpu.rs/) (Vulkan, DX12, Metal)  
- **CPU side**: lightweight, built on a custom ECS  
- **Physics**: [`rapier3d`](https://rapier.rs/) integration  
- **Examples** are small, readable and hackable; `skinned_demo` doubles as the visual regression test  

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
- LOD selection based on projected size.  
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
| `courier` | Third-person prototype: animation graph, game UI (EN/RU), pak-loaded level, streamed textures. Not launched in the 2026-12-05 pass. |
| `skinned_demo` | Skinned rigs, IK, TAA/GTAO/VSM. `--screenshot` was run headless on lavapipe. `--golden` was not. |
| `dino_runner` | 3D endless runner (jump `Space`/`Up`/`W`, restart `R`). Not launched. |
| `dino_game` | Legacy raw-winit loop. Not launched. |
| `ragdoll_demo` | Headless ragdoll. Ran, exit 0. |
| `net_chat` | UDP chat. `--selftest` ran, exit 0. |
| `audio_lab` | Cue selftest. Ran, exit 0, no sound card. |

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
- **Headless frames.** `skinned_demo --screenshot <dir> [--size WxH] [--times 5,10]` renders
  offscreen and writes PNGs. The offscreen path now matches the window (sun shadows used to stay
  off until the first resize because of a shadowed `vsm_info_buffer`).
- **Golden frames.** `skinned_demo --golden crates/redox_core/tests/golden` renders three fixed
  frames and compares them with the stored images (exit code 1 on a mismatch);
  `--update-golden` rewrites the references after an intentional change.
- **Sun shadows** come from a virtual shadow map clipmap (5 levels from 16 m, 256 px pages).
  A compute pass (`vsm_request.wgsl`) tells the CPU which pages the visible pixels need, the
  pool evicts the least recently used page, and windows follow the camera in page steps.
- **Look.** Tone mapping writes linear values to sRGB targets (it used to be encoded twice);
  `Renderer::set_ibl_intensity` scales environment lighting.

---

## 20) Roadmap

The day/week/month lists that used to sit here are stale. They still said networking, ragdolls, navigation, and CI were future work. Those crates and a CI file are in the tree; the 2026-12-05 run is what [Status](#status--known-limitations) records. An owner note from 2026-10-17 took Linux, macOS, and non-Vulkan backends out of the plan. This pass ran on Linux anyway, on lavapipe only.

Execution notes, not a promise: [`docs/PLAN_EXECUTION.md`](docs/PLAN_EXECUTION.md), [`docs/PLAN_TECH_OVERVIEW.md`](docs/PLAN_TECH_OVERVIEW.md).

Details and history: [`PROGRESS.md`](PROGRESS.md), [`CHANGELOG.md`](CHANGELOG.md),
[`docs/PLAN_TEXTURES.md`](docs/PLAN_TEXTURES.md), [`ARCHITECTURE_REALITY.md`](ARCHITECTURE_REALITY.md).

## 21) Tech stack

Rust 1.96 (MSRV 1.95, edition 2024) · wgpu 30 · winit 0.30 · egui 0.36 · rapier3d 0.36 · kira 0.12 · glam 0.33 ·
ktx2, ruzstd, basis-universal · lz4_flex · gilrs · postcard.

## 22) License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
