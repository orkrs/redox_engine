# Maratrauma

A cooperative 3D first-person submarine crew simulator built on the RedOx
engine stack, inspired by the mechanics of Barotrauma (original code and
procedural art; the design digest was derived from a user-compiled
encyclopedia of the source game's systems).

You are one of five crew on a deep-sea submarine: captain, engineer,
mechanic, medic and security officer. Solo play switches bodies (Tab) and
delegates the rest to role bots with a real emergency task queue:
treat → extinguish → patch → repair → heal → man your post.

## Systems

- **Compartments**: six sealed volumes (reactor, engine room, cargo, medbay,
  bridge, airlock/turret) each tracking water, oxygen and fire. Doors isolate
  compartments; water and air flow through open doors.
- **Power grid**: reactor with fuel rods, heat and auto/manual throttle,
  battery bank, consumers (engine, pumps, oxygen generator, fabricator,
  turret, sonar) and brownouts when demand exceeds generation.
- **Damage control**: hull breaches flood compartments, pumps fight them,
  fire damages devices and can burn new breaches, depth/crush pressure is a
  constant threat handled by ballast trim at the helm.
- **Stations** (E opens the panel): reactor, helm & sonar, fabricator,
  med station, turret scope. Hold E to patch, repair, extinguish, treat,
  mine.
- **Creatures**: boarding crawlers, exterior spitters and a ramming raptor;
  turret defence, personal harpoon/SMG fire, creature loot.
- **Expeditions**: EVA from the airlock with an oxygen tank — mine crystal
  nodes on the seabed, return before the tank runs dry.
- **Crafting**: fabricator recipes (O₂ tanks, bandages, ammo, fuel rods,
  welding fuel, medkits) and ammo deconstruction.
- **Campaign slice**: dock departure → cargo delivery → EVA mining →
  nest clearing → deep final run. Marks bank persists between sessions.
- **Co-op today**: hot-swappable possession + full bot crew; the Sim is
  deterministic and stepped from per-crew inputs, ready for networked
  transport on `redox_net` (roadmap, see CHANGELOG).

## Controls

| Input | Action |
|---|---|
| WASD + mouse | move / look (first person, possessed crew member) |
| Space / C (outside) | swim up / down |
| Shift | sprint |
| E (tap) | station panel / door / airlock |
| E (hold) | patch, repair, extinguish, treat, mine |
| LMB | fire personal weapon |
| Tab | switch possessed crew member |
| Esc | close panel / pause |

## Run

```bash
cargo run -p maratrauma --release                        # windowed game
cargo run -p maratrauma --release -- --selftest          # bot crew runs the whole voyage
cargo run -p maratrauma --release -- --bench --frames 600 --size 1920x1080
cargo run -p maratrauma --release -- --shot --frames 960 --size 1280x720
```

`--shot` writes offscreen PNGs to `/tmp/gigatool/mara_shots/` (no window).

## Layout

- `src/sim.rs` — deterministic core: compartments, power, fluids, fire,
  crew survival, creatures, missions, crafting, interactions.
- `src/bots.rs` — crew AI (priorities, door-aware movement, EVA mining).
- `src/scene.rs` — procedural 3D: interior, stations, crew bodies,
  creatures, EVA exterior, weapon viewmodel, particles.
- `src/ui.rs` — RU/EN localization, menus, HUD, station panels.
- `src/meta.rs` — persistent marks profile, headless selftest, unit tests.
- `src/main.rs` — FPS windowed loop, offscreen bench/shot probes.
