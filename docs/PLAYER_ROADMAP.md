# A shippable RedOx player: first vertical slice

The existing editor `--play` path loads the project and renders a PIE sandbox,
but its gameplay tick advances StateTree with a synthetic distance and fixed
argument. The cook command produces a resource PAK and a report, not a
self-contained runnable game. This roadmap is an implementation sequence, not
a claim that either entry point already meets the release requirements.

## 1. One runtime schedule, two hosts

- Add a small runtime host API that owns its `World`, initializes scenes, routes
  input actions, does fixed-step simulation, and sends an interpolated view to
  the renderer. Prefer the existing schedule, physics, input, and event
  facilities to new abstractions. Keep the platform event loop out of the
  fixed-step simulation.
- Route editor PIE and standalone/headless player through that same schedule.
  Editor camera, inspectors and gizmos remain editor-only. Pause, single-step,
  stop and restart affect the runtime host; stop leaves the open scene, undo
  state, assets and on-disk files unchanged.
- Gate: a scripted input trace moves a controllable character into a collider
  and triggers one StateTree transition. Compare the same fixed-step trace,
  transition and contact count in the PIE and headless hosts. Test pause and
  restart; assert there are no editor-only entities in the player world.

## 2. Package an actual game

- Define a versioned runtime manifest with the entry scene, asset index, enabled
  runtime features, and compatible player version. Cook runtime scene data
  explicitly, strip editor-only content, and resolve referenced assets and their
  dependencies before publishing.
- Export a platform player, manifest, and required PAKs as one generation.
  Stage and verify the whole generation, then publish it. Do not use the project
  checkout, generated editor caches, or the user's working directory at runtime.
  Treat absent required assets as build errors.
- Gate: export a sample to a fresh directory, make the source unavailable,
  launch from an unrelated working directory, reach the playable scene, and
  record the same gameplay trace. Run on Linux and Windows; verify actionable
  startup errors for a missing PAK, missing entry scene, and incompatible manifest.

## 3. Prove the editor loop before broad feature work

Maintain one project that can be authored with editor tools: import the fixture
mesh and its textures, assemble a scene, set a camera and collision, bind an input
action, play, stop, save, reopen, export, and run outside the editor. Keep the
headless portion in CI; run GUI and GPU smoke on supported runners without
rewriting source projects on validation failure. Save baseline p95 CPU/GPU frame
times, peak memory, boot latency and cook time at fixed settings before drawing
conclusions about renderer backend changes.
