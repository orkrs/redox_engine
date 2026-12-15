# ADR 0019: GAS-lite is frozen as a tested minimum, not a product

Status: accepted (F11-02; autonomous decision within the owner's Phase 11
scope, 2026-12-15)

## Context

Phase 11 (F11-02) offered two honest outcomes for GAS-lite: expand it toward a
product (tags, effect stacking rules, targets, gameplay events — each with
tests), or freeze it as a foundation stub with an honest crate README.

The crate is two files (~760 lines) with 8 tests. Its GAS half
(`AttributeSet`, `Ability`, `GameplayEffect`, `ActiveEffects`, two systems,
`try_activate_ability`) is coherent and tested, and `AttributeSet` carries a
full reflect schema consumed by the editor. But **no game consumes it**:
courier (the only playable demo) drives health-like state ad hoc, and the
editor only spawns `AttributeSet::default_character()` next to StateTree demo
agents for the debugger. The StateTree half, by contrast, is live product
surface: the editor's StateTree visualizer paints it and spawns patrol/chase
agents from it (F11-03).

Expanding GAS now would mean designing tags/stacking/targeting against zero
real gameplay — the classic speculative-framework trap. The freeze costs
nothing: the minimum is small enough to evolve once a game actually needs
abilities, and the reflect shapes the editor depends on stay stable meanwhile.

## Decision

- **GAS-lite is frozen.** `AttributeSet`, `Ability`, `GameplayEffect`,
  `ActiveEffects`, `ability_cooldown_system`, `gameplay_effect_system`,
  `try_activate_ability` and `knockback_impulse` are bugfix-only. No new
  features (no tags, stacking policies, targets, cues or prediction) until a
  game consumer exists.
- **StateTree is not frozen.** `state_tree` remains active surface (F11-03
  polish applies to its visualization, not its runtime semantics, without a
  separate decision).
- The crate gets an honest `README.md` stating the split (live StateTree vs
  frozen GAS minimum) and the freeze terms; `lib.rs` docs say the same.
- **Unfreeze triggers:** a game (starting with courier-scale scope) that needs
  cooldowns/costs/effects in its loop, at which point expansion lands with a
  test per mechanism and a superseding ADR. Removal of any frozen item also
  requires a superseding ADR (editor reflect schema + debugger depend on the
  shapes).

## Consequences

- Phase 11 acceptance ("gameplay systems either work or are honestly frozen")
  is met for F11-02 via this ADR + README.
- Nobody should build gameplay on GAS-lite expecting the API to grow under
  them; the README routes them to the freeze note first.
- The 8 existing tests pin the frozen behavior; they must stay green.
