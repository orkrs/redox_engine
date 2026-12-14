# ADR 0012: Keep the in-house gizmo; extend it to the ImGuizmo interaction model

Status: accepted (F5-09; evaluated 2026-12-14 against the offline registry cache)

## Context

F5-09 asked to evaluate `transform-gizmo-egui` against the in-house gizmo
(`crates/redox_editor_viewport/src/gizmo.rs`) and fill the gaps versus
ImGuizmo: per-axis operation bitmask, uniform scale, three snap arrays,
local bounds, ray-plane drags per handle, axis flip/limits, and
hovered/active handle highlighting.

Findings:

- `transform-gizmo-egui` is absent from `Cargo.lock` and from the local
  cargo registry cache (checked 2026-12-14: no `*gizmo*.crate` file). The
  workspace supports offline builds; adopting it is not possible without
  network access, and its egui-version compatibility with the pinned
  egui 0.36.2 could not be verified.
- The in-house gizmo already had axis picking, translation/rotation
  snapping and per-mode math; the missing pieces were interaction-model
  features, not rendering.

## Decision

Extend the in-house gizmo (no new dependency):

- `GizmoHandle { X, Y, Z, XY, YZ, XZ, Screen, Uniform }` replaces the
  axis-only pick; `pick_handle` scores ray-to-geometry distance
  (line-to-segment for axes, plane-rectangle hit for planes, center sphere
  for screen/uniform) with an ops bitmask (`OP_TRANSLATE_*`, `OP_ROTATE_*`,
  `OP_SCALE_*`, `ALL_OPS`) restricting what picking may return.
- Drag planes follow the handle (coordinate planes for plane handles,
  camera plane for axes/screen/uniform); `GizmoSpace::{World, Local}`
  rotates axes and drag planes by the entity rotation. The dock's Local
  toggle (previously a dead `local_space` flag) and Snap toggle are wired.
- `GridSettings` carries per-axis translation steps `[f32; 3]`, an angle
  step and a scale-factor step; scale is per-axis for axis handles and
  uniform only for the center cube.
- `bounds_min`/`bounds_max` clamp translation; `scale_limits` +
  `allow_flip` clamp/mirror resulting scale components.
- Overlay draws rotated axes, plane outlines and the uniform cube with
  hovered/active highlighting (`build_gizmo_lines`); hover picking runs on
  cursor move when not dragging.

## Consequences

- No dependency risk and full control of the interaction model; the cost is
  maintaining picking/drag math in-repo (covered by `gizmo_snap_grid`
  integration tests through the public API: per-axis snap, ops mask, plane
  drag, local space, uniform scale, bounds, flip/limits).
- Known approximation: picking scores are 3D ray-to-geometry distances, not
  screen-space pixel distances; at grazing camera angles along an axis the
  center/axis precedence is heuristic (documented in `pick_handle`).
