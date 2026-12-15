# ADR 0020: StateTree editor deferred; runtime + visualizer stay

Status: accepted (F11-03; autonomous decision within the owner's Phase 11
scope, 2026-12-15)

## Context

Phase 11 (F11-03) asked for StateTree applicability: either a tree editor in
RedOx Studio, or at minimum a visualizer of current state, or an ADR freezing
the question like F11-02.

What exists today: the editor's node canvas already **visualizes** any
selected agent's tree — nodes laid out from the tree itself, transition edges
labelled with their conditions, the active leaf highlighted, the blackboard
(`distance_to_target`, elapsed time, flags, floats) read out next to it, and a
built-in patrol/chase demo when nothing is selected. F11-03 polished exactly
that: recursive condition labels (`dist≤5 ∧ ¬flag:dead` instead of a bare
"and"), a sorted blackboard readout, a truthful demo/no-agent empty state,
and headless tests for all of it.

What does **not** exist: a tree *asset*. Trees are built in code
(`StateTreeBuilder`, `sentinel_patrol_chase()`); there is no `.rtree` format,
no cook step, no scene serialization for `StateTreeComponent`. A graphical
tree editor without an asset format would edit throwaway in-memory graphs —
the canvas could not save, reload, or undo them against the scene. Building
the editor first and the format second inverts the dependency.

## Decision

- **Defer the tree editor.** The visualizer is the supported editor surface
  for now; trees are authored in code via `StateTreeBuilder`.
- **Keep the runtime untouched.** No semantics changes to `StateTree`,
  conditions or the blackboard as part of this decision (visualizer polish
  only). GAS-side freeze is ADR 0019; this ADR covers only the editor side.
- **Unfreeze triggers:** (a) a serialized tree format exists (bake/cook or
  scene-component serialization with round-trip tests), and (b) a consumer
  needs to author trees without recompiling. Then the editor lands on the
  existing canvas: node positions from the asset, edges from transitions,
  undo through the editor's existing transaction stack.

## Consequences

- Phase 11 acceptance for F11-03 ("tree visible in editor or ADR") is met by
  the visualizer, with this ADR recording why editing waits.
- The visualizer must stay truthful: when no agent is selected it says it is
  showing the built-in demo, never implying a live tree.
- Anyone proposing editor work here starts from the asset format, not the
  canvas widgets.
