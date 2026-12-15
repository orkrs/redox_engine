# Rollout

An endless low-poly roller built on the RedOx engine stack: a ball sprints
down a procedurally generated three-lane track, speed ramps from 8 to 26 m/s,
and a single crash ends the run.

## Features

- **Deterministic core**: the whole game is a pure `Sim` (seeded chunk
  generation, fixed-step physics, no rendering types), shared by the windowed
  game, the headless `--selftest` and the offscreen `--bench`/`--shot` probes.
- **Obstacles**: low jumpable barriers (with coin arcs over them), tall walls
  across two lanes with a single gap, single tall blocks, and *swing gates*
  that sweep laterally with time.
- **Pickups**: coins, cyan **boost pads** (super-jump), teal **magnets**
  (6 s coin attraction), and **near-miss bonuses** for close passes (+15).
- **Procedural world**: chunked track with kerbs and lane paint, decor from
  vendored Kenney CC0 low-poly models (trees, rocks, bushes, logs, mushrooms,
  stumps, grass tufts) loaded from OBJ+MTL at startup.
- **Presentation**: particles (coin sparkles, crash embers, boost/magnet
  bursts), rolling ball, speed-reactive FOV, HDR sky + IBL, VSM shadows,
  GTAO, bloom; Sharp AA by default.
- **UI**: menu / HUD / pause / game-over screens with RU/EN localization,
  IME-capable name field, keyboard and mouse navigation, persistent best
  (distance + coins) in the temp dir.
- **Meta progression**: coins banked per run fund a **shop** — 4 ball skins,
  3 ground trails and 4 upgrades (magnet time, coin value, near-miss bonus,
  gentle start) that feed the Sim through `SimConfig`. Nine lifetime goals
  pay bank rewards. The profile (`src/meta.rs`) persists in the temp dir
  next to the best-distance file; cosmetics never affect determinism.

## Controls

| Input | Action |
|---|---|
| A/D, ←/→, or mouse | steer |
| Space, W, ↑ | jump |
| Esc | pause / back |
| F9 | RenderDoc frame capture (when launched under RenderDoc) |

## Run

```bash
cargo run -p rollout_game --release                      # windowed game
cargo run -p rollout_game --release -- --selftest        # 3600-tick autopilot survival check
cargo run -p rollout_game --release -- --bench --frames 600 --size 1920x1080
cargo run -p rollout_game --release -- --shot --frames 480 --size 1280x720
```

`--shot` writes PNGs to `/tmp/gigatool/rollout_shots/` for headless visual QA
(no window required).

## Assets

Models in `assets/lowpoly/` come from the **Kenney Nature Kit**
(https://kenney.nl/assets/nature-kit), CC0 1.0 — see `assets/lowpoly/LICENSE_CC0.txt`.
Only the OBJ+MTL pairs used as decor are vendored (16 models, ~180 KB total);
the loader normalizes each to unit height with its origin at bottom-centre.

## Layout

- `src/main.rs` — the whole game: `Sim` core, chunk generation, rollout
  autopilot (used by `--selftest`/`--bench`/`--shot`), particles, scene
  assembly, OBJ loader, UI screens, windowed loop, offscreen probes.
- The crate is a workspace member (`crates/rollout_game`) and follows the
  workspace lockstep versioning (`0.2.0+wgpu`, see ADR 0024).
