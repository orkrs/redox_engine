# redox_gameplay

Gameplay attributes/abilities/effects (GAS-lite) + StateTree for AI and game flow.

## Status (honest)

- **StateTree — live.** The editor's StateTree debugger/visualizer
  (`redox_editor_ui::node_canvas`) consumes `StateTreeComponent`/`StateTree` today,
  including the patrol/chase demo agent spawned from the editor.
- **GAS-lite — frozen, not a product.** Attributes, abilities and timed effects are a
  small, tested minimum with **no game consumer yet** (courier does not use them).
  Per ADR 0019 the GAS API surface is bugfix-only until a real game drives it;
  expanding it speculatively (tags, effect stacking, targets, events) was explicitly
  rejected. See `docs/adr/0019-gas-lite-freeze.md`.

## What's inside

Two files, ~760 lines, 8 tests (3 unit + 5 integration):

| Piece | What it is |
|---|---|
| `AttributeSet` | Health + stamina `Attribute`s (current/max, clamped), with full `Reflect` schema (editor-inspectable). |
| `Ability` | Plain descriptor: application id, cooldown, stamina cost. `ready()` when the cooldown elapsed. |
| `GameplayEffect` / `ActiveEffects` | Timed modifiers (`dot`, `instant_heal`): per-second health/stamina deltas over a duration. |
| `ability_cooldown_system` / `gameplay_effect_system` | ECS systems advancing cooldowns and applying/exp­iring effects. |
| `try_activate_ability` | Checks cooldown + stamina, pays the cost, starts the cooldown. Game code applies the effect itself. |
| `knockback_impulse` | Direction normalization helper for gameplay events. |
| `state_tree` | Hierarchical state machine: `StateTree`/`StateNode`/`StateTransition`/`TransitionCondition`, blackboard `StateTreeContext` (bool/float flags), `StateTreeBuilder`, `StateTreeComponent`, `state_tree_system`, patrol/chase preset used by the editor demo. |

## Using it

```rust
use redox_gameplay::{AttributeSet, Ability, try_activate_ability};

let mut attrs = AttributeSet::default_character();
let mut dash = Ability::new(1, 2.0, 20.0);
if try_activate_ability(&mut attrs, &mut dash) {
    // apply the dash in game code
}
// per frame:
redox_gameplay::ability_cooldown_system(&mut world, dt);
redox_gameplay::gameplay_effect_system(&mut world, dt);
```

StateTree agents: attach `StateTreeComponent::patrol_chase()` (or build with
`StateTreeBuilder`) and run `state_tree_system`; the editor visualizer shows the
active state of a selected agent.

## Freeze terms (ADR 0019)

Bugfixes and tests welcome; new GAS features require a game consumer first and a
superseding ADR. Removing a frozen item likewise needs a superseding ADR because
the editor reflect schema and debugger depend on the current shapes.
