# Product workflow gates

These gates turn “Godot-level” into tests on small, complete games.
A gate defines a RedOx milestone; passing one example does not imply feature
parity or that the engine is ready for all projects. The state below distinguishes
available foundations from integrated player workflows.

| Area | Foundation / current boundary | Release gate |
| --- | --- | --- |
| Build & export | Deterministic asset closure and cook reports; no verified standalone export. | Export a starter project to a clean directory as a versioned player + PAK + start manifest. Move the source away and launch from a different working directory on Windows and Linux; missing or incompatible input must fail before rendering. |
| Editor, scenes & undo | Scene documents, editor panels, PIE snapshots and undo primitives. Scene-load errors now preserve ECS state. | Author a scene with hierarchy, materials and input, undo/redo a grouped edit, save and reopen and restore from autosave. Recovered scene, source SHA256, and expected selection/undo behavior must agree. |
| Assets | GUID registry, importer and multi-file glTF cook closure. Runtime source-aware glTF import is a separate boundary. | Load a multi-file cooked model and verify its geometry and texture bytes directly from PAK without extracting or opening a development directory. Edit equivalent loose content and confirm dependency refresh and stable GUIDs. |
| Runtime & scripting | Engine dispatcher, physics/input plugins and scripting facilities exist; editor and standalone still do not share a verified gameplay schedule. | A fixed input trace drives movement, contact and a scripted transition identically on headless, editor PIE and exported runs. Pause/step/stop preserve the authoring world and dev files. Script errors surface to the editor without losing authoring edits. |
| Rendering | wgpu path, material/lighting systems and optional GPU goldens; portability/performance of all paths is unverified. | A 2D and a 3D fixture exercise transforms, lighting, transparency, animation and scene transitions. Compare legacy/DAG culling to a CPU reference, then set CPU/GPU p95 budgets measured on representative hardware. |
| Physics & navigation | ECS/physics bridge, controllers, avoidance and pathfinding. | Exercise fixed steps at varied render FPS and repeatable collisions and navigation on scenes saved/reopened from the editor. Verify teleports and 1,000 spawn/despawn cycles without stale physics/nav state; benchmark busy scenes before tuning. |
| UI, audio & input | UI, audio and input crates; full authoring-to-export flow unproven. | Ship a main menu, pause menu, localized settings and volume/mute controls. Verify keyboard/gamepad rebinding, input focus, playback across scene changes and fallback with no device. |
| Networking | Net transport, prediction and replication foundations; no latency sweep for a complete exported game. | Two exported players connect to a clean host, move, disconnect/reconnect and hand off scene state with simulated 0/80/150 ms latency and configured loss. The same authoritative inputs must produce equivalent state without duplicate ticks. |
| Platforms, perf & docs | Linux and Windows CI definitions; this milestone's focused run is not physical GPU/hardware certification. | Run headless gates on Windows/Linux, and GPU fixtures on representative physical devices. Record cold boot, import/cook, p95 frame time and peak memory, pin sample projects, and publish exact setup commands, supported features and known limitations. |

## Shared editor and runtime capabilities

Prefer one engine implementation and one baseline configuration for editor
viewport and runtime. Expose engine features through editor controls instead
of implementing reduced editor-only substitutes. Keep intentional authoring
overrides separate from runtime settings. Gate unsupported features on actual
adapter capabilities and make unavailable features and fallbacks visible in
diagnostics. Use existing virtual geometry and virtual shadows wherever the
shared renderer supports them. TSR is explicitly off for this milestone.

## Ordered integration

1. Keep targeted regressions running while fixing entry-point failures. Do not
   silently lower existing checks to turn the build green.
2. Add a source-aware loader seam and prove direct PAK loading before designing
   the exported player's content API. Keep authoring I/O separate from runtime
   package I/O; no fallback to the editor's working directory.
3. Put cooked start-scene loading behind an explicit runtime manifest and build
   a headless packaged-player smoke first. Then share the schedule with PIE and
   add a windowed exported build.
4. Only revise renderer/backend architecture after a fixed-content baseline
   identifies an actual bottleneck, and keep the old path available until the
   replacement passes behavior and performance gates.
