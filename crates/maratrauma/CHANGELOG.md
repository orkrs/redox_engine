# Changelog

All notable changes to Maratrauma. Format follows Keep a Changelog loosely;
the workspace `CHANGELOG.md` at the repo root remains the engine record.

## [Unreleased]

### Added
- Standalone `maratrauma` crate: cooperative 3D first-person submarine sim.
- Six-compartment simulation (water / oxygen / fire / doors), power grid with
  reactor heat, fuel rods, batteries and brownouts, ballast/depth control.
- Five crew roles with skills; bot AI with emergency priorities (treat,
  extinguish, patch, repair, heal, man post) and door-aware movement.
- Possession switching (Tab) for solo command of the whole crew.
- Creatures: boarding crawlers, exterior spitters, ramming raptor; manned
  turret defence and first-person personal weapon.
- EVA expeditions through the airlock: oxygen tank, seabed mining nodes.
- Fabricator crafting (6 recipes), deconstruction, shared stores.
- Campaign slice: departure → cargo → mining → nest → deep final run;
  persistent marks profile in the temp dir.
- Station panels (reactor / helm / fabricator / med / turret), RU/EN HUD,
  main menu, how-to-play, pause, victory/defeat screens.
- Headless verification: `--selftest` (bot crew completes the voyage),
  `--bench`, `--shot`; unit tests for flooding/patching, reactor brownout
  and crafting.

### Known limits / next
- Real networked co-op not wired yet (deterministic sim is input-driven and
  ready for `redox_net` replication; bots + possession cover solo play).
- No dock economy/shop between legs yet; marks only accumulate.
- Interior dressing is greybox-grade: station consoles sit along the walls
  and the captain's default view faces a divider close-up; portholes and
  set dressing need a polish pass (camera spawn yaw, console placement).
- Diseases beyond bleeding/hypoxia/burns, talents, genetics, wiring logic,
  shuttles and additional creature families are roadmap items.
