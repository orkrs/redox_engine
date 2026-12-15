//! demo_roll: an endless roller — a ball sprints down an endless three-lane
//! track, you steer (A/D, arrows or mouse), jump low barriers (Space), dodge
//! tall ones, and hoover up coins. Speed ramps with distance; one crash ends
//! the run. Built on the game stack: deterministic Sim core (shared with the
//! headless `--selftest`), procedural chunk generation, particle bursts,
//! game-UI screens with RU/EN localization and an IME name field, persistent
//! best distance between runs.
//!
//! Run:       cargo run --example demo_roll -p redox_core --release
//! Self-test: cargo run --example demo_roll -p redox_core --release -- --selftest
//! Bench:     cargo run --example demo_roll -p redox_core --release -- --bench [--frames N] [--size WxH]
//!            (offscreen render loop with an autopilot driver; prints
//!            avg/p50/p95 frame times — the "how fast is a real game" probe)

#![allow(clippy::unwrap_used)]

#[path = "common/renderdoc.rs"]
mod renderdoc;

use std::collections::BTreeMap;
use std::time::Instant;

use redox_core::config::EngineConfig;
use redox_core::window::RunClosure;
use redox_core::window::create_window;
use redox_ecs::World;
use redox_input::InputState;
use redox_math::{Mat4, Quat, Vec3};
use redox_render::camera::Camera;
use redox_render::context::RenderContext;
use redox_render::frame::FrameView;
use redox_render::light::{DirectionalLight, LightScene};
use redox_render::material::Material;
use redox_render::mesh::primitive;
use redox_render::{RenderObject, Renderer};
use redox_ui::UiContext;
use redox_ui::game::paint::{egui_measure, paint};
use redox_ui::game::{
    Direction, Focus, Localization, Node, ScreenStack, TextEditState, UiScale, layout_localized,
};
use winit::event::{ElementState, MouseButton};
use winit::keyboard::{KeyCode, PhysicalKey};

// ---------------------------------------------------------------------------
// Simulation core (pure, deterministic — shared by window, selftest, bench)
// ---------------------------------------------------------------------------

const CHUNK_LEN: f32 = 24.0;
const LANES: [f32; 3] = [-2.4, 0.0, 2.4];
const BALL_R: f32 = 0.5;
const TRACK_HALF: f32 = 3.3;
const START_SPEED: f32 = 8.0;
const MAX_SPEED: f32 = 26.0;
const GRAVITY: f32 = 26.0;
const JUMP_VELOCITY: f32 = 10.5;
const COIN_SCORE: u32 = 25;

const EN: &str = "\
title = ROLL
menu.name = Name
menu.play = Play
menu.quit = Quit
menu.best = Best: {d} m · {c} coins
menu.lang = Language: EN
menu.hint = A/D or mouse — steer · Space — jump · Esc — pause
hud.dist = Distance {d} m
hud.coins = Coins
hud.coins.one = {n} coin
hud.coins.other = {n} coins
hud.speed = {s} km/h
hud.hint = A/D steer · Space jump · Esc pause
pause.title = Paused
pause.resume = Resume
pause.menu = Main menu
over.title = Crash!
over.dist = Distance {d} m · {c} coins
over.record = New record!
over.again = Roll again
";

const RU: &str = "\
title = КАТИСЬ
menu.name = Имя
menu.play = Играть
menu.quit = Выход
menu.best = Рекорд: {d} м · {c} монет
menu.lang = Язык: RU
menu.hint = A/D или мышь — рулить · Пробел — прыжок · Esc — пауза
hud.dist = Дистанция {d} м
hud.coins = Монеты
hud.coins.one = {n} монета
hud.coins.few = {n} монеты
hud.coins.many = {n} монет
hud.speed = {s} км/ч
hud.hint = A/D рулить · Пробел прыжок · Esc пауза
pause.title = Пауза
pause.resume = Продолжить
pause.menu = Главное меню
over.title = Крушение!
over.dist = Дистанция {d} м · монет: {c}
over.record = Новый рекорд!
over.again = Катиться снова
";

fn localization() -> Localization {
    let mut loc = Localization::new("en");
    loc.add_language("en", EN).unwrap();
    loc.add_language("ru", RU).unwrap();
    loc
}

/// SplitMix64 stream for chunk generation (deterministic per chunk index).
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n.max(1)
    }
    fn f32_range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * (self.next_u64() % 10_000) as f32 / 10_000.0
    }
}

#[derive(Clone, Debug)]
struct Obstacle {
    /// First lane covered (0..2); `lanes` counts covered lanes from here.
    lane: u8,
    lanes: u8,
    /// Distance into the chunk (metres from its near edge, along -Z).
    dz: f32,
    /// Top height: low barriers (~0.9) can be jumped, tall ones (2.3) cannot.
    top: f32,
}

impl Obstacle {
    fn center_x(&self) -> f32 {
        LANES[self.lane as usize] + (self.lanes as f32 - 1.0) * 1.2
    }
    fn half_width(&self) -> f32 {
        self.lanes as f32 * 1.2
    }
}

#[derive(Clone, Debug)]
struct Coin {
    lane: u8,
    dz: f32,
    dy: f32,
    taken: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DecorKind {
    Tree,
    Rock,
    Bush,
}

#[derive(Clone, Copy, Debug)]
struct Decor {
    x: f32,
    dz: f32,
    kind: DecorKind,
    scale: f32,
    rot: f32,
}

#[derive(Clone, Debug, Default)]
struct Chunk {
    obstacles: Vec<Obstacle>,
    coins: Vec<Coin>,
    decor: Vec<Decor>,
}

fn gen_chunk(index: i32) -> Chunk {
    let mut rng = Rng(0x5EED_2024 ^ (index as u64).wrapping_mul(0x2545_F491_4F6C_DD1D));
    let mut chunk = Chunk::default();
    // Decorations always (also on the gentle first chunk).
    for _ in 0..7 {
        let side = if rng.below(2) == 0 { -1.0 } else { 1.0 };
        chunk.decor.push(Decor {
            x: side * rng.f32_range(5.8, 9.5),
            dz: rng.f32_range(0.0, CHUNK_LEN),
            kind: match rng.below(3) {
                0 => DecorKind::Tree,
                1 => DecorKind::Rock,
                _ => DecorKind::Bush,
            },
            scale: rng.f32_range(0.8, 1.5),
            rot: rng.f32_range(0.0, std::f32::consts::TAU),
        });
    }
    if index <= 0 {
        // Gently opening stretch: a coin line in the middle lane.
        for i in 0..5 {
            chunk.coins.push(Coin {
                lane: 1,
                dz: 9.0 + i as f32 * 1.8,
                dy: 0.75,
                taken: false,
            });
        }
        return chunk;
    }

    let difficulty = (index as f32 / 40.0).clamp(0.0, 1.0);
    let mut dz = rng.f32_range(4.0, 7.0);
    while dz < CHUNK_LEN - 3.0 {
        let roll = rng.below(100) as f32 / 100.0;
        let wall_chance = 0.10 + 0.25 * difficulty;
        if roll < wall_chance && index >= 2 {
            // Wall across two lanes; the gap lane is the only way through.
            let gap = rng.below(3) as u8;
            for lane in 0..3u8 {
                if lane != gap {
                    chunk.obstacles.push(Obstacle {
                        lane,
                        lanes: 1,
                        dz,
                        top: 2.3,
                    });
                }
            }
        } else if roll < wall_chance + 0.35 {
            chunk.obstacles.push(Obstacle {
                lane: rng.below(3) as u8,
                lanes: 1,
                dz,
                top: 2.3,
            });
        } else {
            let lane = rng.below(3) as u8;
            chunk.obstacles.push(Obstacle {
                lane,
                lanes: 1,
                dz,
                top: 0.9,
            });
            // Reward the jump with an arc of coins over the low barrier.
            if rng.below(100) < 45 {
                for (off, dy) in [(-1.4, 1.0), (0.0, 1.7), (1.4, 1.0)] {
                    chunk.coins.push(Coin {
                        lane,
                        dz: dz + off,
                        dy,
                        taken: false,
                    });
                }
            }
        }
        // Row spacing grows with the speed reached at this chunk
        // (speed^2 = 64 + 0.36 * distance under the ramp) so a lane change
        // between rows stays physically possible at high speed.
        let speed_at_chunk = (64.0 + 0.36 * CHUNK_LEN * index as f32).sqrt();
        let spacing_lo = (speed_at_chunk * 0.42).max(6.0);
        dz += spacing_lo + rng.f32_range(0.0, 2.5);
    }

    // A straight coin line in a random lane, kept clear of tall obstacles.
    if rng.below(100) < 60 {
        let lane = rng.below(3) as u8;
        let start = rng.f32_range(2.0, 8.0);
        for i in 0..5 {
            let cdz = start + i as f32 * 1.6;
            let blocked = chunk.obstacles.iter().any(|o| {
                o.top > 1.5
                    && o.lane <= lane
                    && lane < o.lane + o.lanes
                    && (o.dz - cdz).abs() < 1.2
            });
            if !blocked {
                chunk.coins.push(Coin {
                    lane,
                    dz: cdz,
                    dy: 0.75,
                    taken: false,
                });
            }
        }
    }
    chunk
}

/// Events drained by the presentation layer after each step (particles/sound).
#[derive(Clone, Copy, Debug, PartialEq)]
enum SimEvent {
    Coin(Vec3),
    Crash(Vec3),
}

/// Pure endless-runner simulation: no rendering types, no ECS — deterministic
/// from (seed, inputs), shared by the windowed game, `--selftest` and `--bench`.
#[derive(Clone)]
struct Sim {
    pos: Vec3,
    vx: f32,
    vy: f32,
    grounded: bool,
    speed: f32,
    time: f32,
    roll_angle: f32,
    coins: u32,
    crashed: bool,
    chunks: BTreeMap<i32, Chunk>,
    next_chunk: i32,
    events: Vec<SimEvent>,
}

impl Sim {
    fn new() -> Self {
        let mut sim = Self {
            pos: Vec3::new(0.0, BALL_R, 0.0),
            vx: 0.0,
            vy: 0.0,
            grounded: true,
            speed: START_SPEED,
            time: 0.0,
            roll_angle: 0.0,
            coins: 0,
            crashed: false,
            chunks: BTreeMap::new(),
            next_chunk: 0,
            events: Vec::new(),
        };
        sim.ensure_chunks();
        sim
    }

    fn distance(&self) -> f32 {
        -self.pos.z
    }

    fn score(&self) -> u32 {
        self.distance() as u32 + self.coins * COIN_SCORE
    }

    fn chunk_index_at(&self, z: f32) -> i32 {
        ((-z) / CHUNK_LEN).floor() as i32
    }

    fn ensure_chunks(&mut self) {
        let current = self.chunk_index_at(self.pos.z);
        while self.next_chunk <= current + 5 {
            let index = self.next_chunk;
            self.chunks.insert(index, gen_chunk(index));
            self.next_chunk += 1;
        }
        self.chunks.retain(|&index, _| index >= current - 1);
    }

    /// One fixed step. `steer` in [-1, 1] (full left/right), `jump` edge-triggered.
    fn step(&mut self, dt: f32, steer: f32, jump: bool) {
        if self.crashed {
            return;
        }
        self.time += dt;
        self.speed = (START_SPEED + self.time * 0.18).min(MAX_SPEED);

        let prev_z = self.pos.z;
        self.pos.z -= self.speed * dt;
        self.roll_angle += self.speed * dt / BALL_R;

        let target_vx = steer.clamp(-1.0, 1.0) * 13.0;
        self.vx += (target_vx - self.vx) * (dt * 10.0).min(1.0);
        self.pos.x = (self.pos.x + self.vx * dt).clamp(-TRACK_HALF, TRACK_HALF);
        if self.pos.x.abs() >= TRACK_HALF {
            self.vx = 0.0;
        }

        if jump && self.grounded {
            self.vy = JUMP_VELOCITY;
            self.grounded = false;
        }
        if !self.grounded {
            self.vy -= GRAVITY * dt;
            self.pos.y += self.vy * dt;
            if self.pos.y <= BALL_R {
                self.pos.y = BALL_R;
                self.vy = 0.0;
                self.grounded = true;
            }
        }

        self.ensure_chunks();
        self.check_collisions(prev_z);
    }

    fn check_collisions(&mut self, prev_z: f32) {
        let current = self.chunk_index_at(self.pos.z);
        for index in (current - 1)..=(current + 1) {
            let Some(chunk) = self.chunks.get_mut(&index) else {
                continue;
            };
            for obstacle in &chunk.obstacles {
                let oz = -(index as f32 * CHUNK_LEN + obstacle.dz);
                // Crossing the obstacle plane this step (ball moves toward -Z).
                if !(prev_z > oz && self.pos.z <= oz) {
                    continue;
                }
                let lateral = (self.pos.x - obstacle.center_x()).abs()
                    < obstacle.half_width() + BALL_R * 0.7;
                if lateral && self.pos.y - BALL_R < obstacle.top {
                    self.crashed = true;
                    self.events.push(SimEvent::Crash(self.pos));
                    return;
                }
            }
            for coin in &mut chunk.coins {
                if coin.taken {
                    continue;
                }
                let cz = -(index as f32 * CHUNK_LEN + coin.dz);
                if (self.pos.z - cz).abs() < 0.95
                    && (self.pos.x - LANES[coin.lane as usize]).abs() < 0.95
                    && (self.pos.y - coin.dy).abs() < 1.15
                {
                    coin.taken = true;
                    self.coins += 1;
                    self.events.push(SimEvent::Coin(Vec3::new(
                        LANES[coin.lane as usize],
                        coin.dy,
                        cz,
                    )));
                }
            }
        }
    }

    fn take_events(&mut self) -> Vec<SimEvent> {
        std::mem::take(&mut self.events)
    }
}

/// Rollout policy: steer to `lane`, jump low barriers covering the predicted
/// position at the barrier plane when within `jump_ahead` seconds of it.
fn rollout_policy(sim: &Sim, lane: usize, jump_ahead: f32) -> (f32, bool) {
    let steer = ((LANES[lane] - sim.pos.x) * 0.75).clamp(-1.0, 1.0);
    let mut jump = false;
    if sim.grounded {
        let current = sim.chunk_index_at(sim.pos.z);
        for index in current..=(current + 1) {
            let Some(chunk) = sim.chunks.get(&index) else {
                continue;
            };
            for obstacle in &chunk.obstacles {
                let oz = -(index as f32 * CHUNK_LEN + obstacle.dz);
                let ahead = sim.pos.z - oz;
                if obstacle.top > 1.2 || ahead <= 0.0 || ahead >= sim.speed * jump_ahead {
                    continue;
                }
                let x_at_plane = sim.pos.x + sim.vx * (ahead / sim.speed);
                if (x_at_plane - obstacle.center_x()).abs() < obstacle.half_width() + 0.45 {
                    jump = true;
                }
            }
        }
    }
    (steer, jump)
}

/// Planning driver for `--selftest`/`--bench`: every few ticks, roll out
/// candidate (lane, jump-timing) policies on cloned sims ~2.5 s ahead and
/// keep the best-scoring one (survival first, then coins).
struct Autopilot {
    lane: usize,
    jump_ahead: f32,
    ticks_left: u32,
}

impl Autopilot {
    fn new() -> Self {
        Self {
            lane: 1,
            jump_ahead: 0.30,
            ticks_left: 0,
        }
    }

    fn decide(&mut self, sim: &Sim) -> (f32, bool) {
        if self.ticks_left == 0 {
            self.replan(sim);
            self.ticks_left = 6;
        }
        self.ticks_left -= 1;
        rollout_policy(sim, self.lane, self.jump_ahead)
    }

    fn replan(&mut self, sim: &Sim) {
        let mut best: Option<(i64, usize, f32)> = None;
        for lane in 0..3usize {
            for jump_ahead in [0.15f32, 0.30, 0.45] {
                let mut clone = sim.clone();
                let coins_before = clone.coins;
                let mut crashed_at: Option<u32> = None;
                for tick in 0..150u32 {
                    let (steer, jump) = rollout_policy(&clone, lane, jump_ahead);
                    clone.step(1.0 / 60.0, steer, jump);
                    if clone.crashed {
                        crashed_at = Some(tick);
                        break;
                    }
                }
                let score: i64 = match crashed_at {
                    Some(tick) => -1_000_000 + tick as i64,
                    None => {
                        let gained = (clone.coins - coins_before) as i64 * 100;
                        let lane_bonus = -((LANES[lane] - sim.pos.x).abs() * 10.0) as i64;
                        gained + lane_bonus
                    }
                };
                if best.is_none_or(|(s, _, _)| score > s) {
                    best = Some((score, lane, jump_ahead));
                }
            }
        }
        if let Some((_, lane, jump_ahead)) = best {
            self.lane = lane;
            self.jump_ahead = jump_ahead;
        }
    }
}

fn selftest() -> bool {
    let mut sim = Sim::new();
    let mut pilot = Autopilot::new();
    for _ in 0..3600 {
        let (steer, jump) = pilot.decide(&sim);
        sim.step(1.0 / 60.0, steer, jump);
        if sim.crashed {
            eprintln!(
                "crash at t={:.1} pos={:?} speed={:.1} vx={:.1}",
                sim.time, sim.pos, sim.speed, sim.vx
            );
            let current = sim.chunk_index_at(sim.pos.z);
            for index in current..=(current + 1) {
                if let Some(chunk) = sim.chunks.get(&index) {
                    for obstacle in &chunk.obstacles {
                        let oz = -(index as f32 * CHUNK_LEN + obstacle.dz);
                        eprintln!(
                            "  chunk {index} obstacle lane={} lanes={} top={} ahead={:.2}",
                            obstacle.lane,
                            obstacle.lanes,
                            obstacle.top,
                            sim.pos.z - oz
                        );
                    }
                }
            }
            break;
        }
    }
    let ok = !sim.crashed && sim.distance() > 150.0 && sim.coins >= 3;
    println!(
        "selftest: distance={:.1}m coins={} crashed={} -> {}",
        sim.distance(),
        sim.coins,
        sim.crashed,
        if ok { "PASS" } else { "FAIL" }
    );
    ok
}

// ---------------------------------------------------------------------------
// Presentation: particles (visual only, lives outside the deterministic Sim)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    life: f32,
    max_life: f32,
    mat: usize,
    size: f32,
}

#[derive(Clone)]
struct Particles {
    items: Vec<Particle>,
    rng: u64,
}

impl Default for Particles {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            rng: 0x5EED_1234,
        }
    }
}

impl Particles {
    fn next01(&mut self) -> f32 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn burst(&mut self, at: Vec3, count: usize, mat: usize, speed: f32) {
        for _ in 0..count {
            let u = self.next01() * 2.0 - 1.0;
            let phi = self.next01() * std::f32::consts::TAU;
            let r = (1.0 - u * u).sqrt();
            let dir = Vec3::new(r * phi.cos(), u, r * phi.sin());
            let s = speed * (0.35 + 0.65 * self.next01());
            let mut vel = dir * s;
            vel.y += speed * 0.55;
            let life = 0.35 + 0.55 * self.next01();
            let size = 0.07 + 0.09 * self.next01();
            self.items.push(Particle {
                pos: at,
                vel,
                life,
                max_life: life,
                mat,
                size,
            });
        }
    }

    fn update(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        for p in &mut self.items {
            p.life -= dt;
            p.vel.y -= 6.5 * dt;
            p.pos += p.vel * dt;
            if p.pos.y < 0.06 {
                p.pos.y = 0.06;
                p.vel.y *= -0.35;
            }
        }
        self.items.retain(|p| p.life > 0.0);
    }
}

// ---------------------------------------------------------------------------
// Renderer setup: meshes, materials, lights (all advanced paths on)
// ---------------------------------------------------------------------------

struct Meshes {
    cube: usize,
    sphere: usize,
    coin: usize,
}

struct Mats {
    track: usize,
    grass: usize,
    curb_red: usize,
    curb_white: usize,
    lane: usize,
    ball: usize,
    low: usize,
    low_cap: usize,
    tall: usize,
    tall_cap: usize,
    coin: usize,
    trunk: usize,
    foliage: usize,
    bush: usize,
    rock: usize,
    spark: usize,
    ember: usize,
}

fn make_meshes(r: &mut Renderer) -> Meshes {
    Meshes {
        cube: r.upload_mesh(&primitive::create_cube()),
        sphere: r.upload_mesh(&primitive::create_sphere(0.5, 24)),
        coin: r.upload_mesh(&primitive::create_torus(0.30, 0.10, 20, 10)),
    }
}

fn emissive(r: &mut Renderer, base: Vec3, glow: Vec3) -> usize {
    let mut m = Material::solid(base);
    m.emissive = glow;
    r.add_material(m)
}

fn make_materials(r: &mut Renderer) -> Mats {
    Mats {
        track: r.add_material(Material::solid(Vec3::new(0.16, 0.17, 0.22))),
        grass: r.add_material(Material::solid(Vec3::new(0.17, 0.37, 0.15))),
        curb_red: r.add_material(Material::solid(Vec3::new(0.72, 0.15, 0.11))),
        curb_white: r.add_material(Material::solid(Vec3::new(0.84, 0.84, 0.80))),
        lane: emissive(r, Vec3::new(0.88, 0.88, 0.82), Vec3::new(0.16, 0.16, 0.14)),
        ball: emissive(r, Vec3::new(0.95, 0.34, 0.14), Vec3::new(0.22, 0.05, 0.015)),
        low: r.add_material(Material::solid(Vec3::new(0.94, 0.54, 0.12))),
        low_cap: emissive(r, Vec3::new(0.98, 0.74, 0.30), Vec3::new(0.10, 0.06, 0.01)),
        tall: r.add_material(Material::solid(Vec3::new(0.70, 0.13, 0.17))),
        tall_cap: emissive(r, Vec3::new(0.90, 0.30, 0.29), Vec3::new(0.08, 0.02, 0.02)),
        coin: emissive(r, Vec3::new(1.0, 0.75, 0.20), Vec3::new(1.6, 1.1, 0.25)),
        trunk: r.add_material(Material::solid(Vec3::new(0.34, 0.21, 0.11))),
        foliage: r.add_material(Material::solid(Vec3::new(0.15, 0.44, 0.17))),
        bush: r.add_material(Material::solid(Vec3::new(0.11, 0.33, 0.13))),
        rock: r.add_material(Material::solid(Vec3::new(0.42, 0.44, 0.48))),
        spark: emissive(r, Vec3::new(1.0, 0.85, 0.30), Vec3::new(3.0, 2.2, 0.6)),
        ember: emissive(r, Vec3::new(1.0, 0.40, 0.10), Vec3::new(2.5, 0.7, 0.15)),
    }
}

fn configure_renderer(r: &mut Renderer) {
    r.set_aa_sharp(true);
    r.set_ssao_enabled(true);
    r.bloom_enabled = true;
    r.set_exposure(0.95);
    r.set_ibl_intensity(0.55);
    load_environment(r);
}

/// HDR sky + image-based lighting from `assets/skybox.hdr` (skipped when missing).
fn load_environment(r: &mut Renderer) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/skybox.hdr");
    let Ok(bytes) = std::fs::read(&path) else {
        log::warn!(
            "no environment at {}; using the flat clear colour",
            path.display()
        );
        return;
    };
    match redox_render::resource::texture::Texture::from_hdr_bytes(
        &r.device, &r.queue, &bytes, "skybox",
    ) {
        Ok(texture) => {
            r.set_environment(&texture);
            r.set_skybox(true);
        }
        Err(e) => log::warn!("failed to decode {}: {e}", path.display()),
    }
}

fn light_scene() -> LightScene {
    let mut sun =
        DirectionalLight::new(Vec3::new(-0.45, 1.0, 0.55), Vec3::new(1.0, 0.94, 0.84), 2.2);
    sun.soft_shadows = false;
    sun.vsm = true;
    LightScene {
        directional: sun,
        ambient: Vec3::new(0.12, 0.14, 0.17),
        points: vec![],
        spots: vec![],
    }
}

// ---------------------------------------------------------------------------
// Scene assembly (rebuilt every frame from Sim + particles)
// ---------------------------------------------------------------------------

fn flat_object(r: &Renderer, model: Mat4, mesh: usize, material: usize) -> RenderObject {
    let bounds = r.get_mesh_bounds(mesh).map_or(
        redox_math::Aabb {
            min: Vec3::splat(-1.0e9),
            max: Vec3::splat(1.0e9),
        },
        |b| b.transform(model),
    );
    RenderObject {
        id: 0,
        shadow_class: redox_render::shadow::ShadowClass::Auto,
        deforms: false,
        pose_version: 0,
        model_matrix: model,
        color: [1.0; 4],
        mesh_index: mesh,
        material_index: material,
        bounds,
    }
}

fn box_at(
    r: &Renderer,
    out: &mut Vec<RenderObject>,
    scale: Vec3,
    rot: Quat,
    pos: Vec3,
    mesh: usize,
    mat: usize,
) {
    out.push(flat_object(
        r,
        Mat4::from_scale_rotation_translation(scale, rot, pos),
        mesh,
        mat,
    ));
}

fn scene_objects(
    r: &Renderer,
    sim: &Sim,
    particles: &Particles,
    meshes: &Meshes,
    mats: &Mats,
    time: f32,
) -> Vec<RenderObject> {
    let mut out = Vec::with_capacity(288);
    let pz = sim.pos.z;
    let current = sim.chunk_index_at(pz);

    // Chunk-sized grass/track/lane segments (small triangles keep the VG
    // cluster cull cheap; a single 240 m slab spans every cluster).
    for index in (current - 1)..=(current + 4) {
        let cz = -(index as f32 * CHUNK_LEN + CHUNK_LEN * 0.5);
        box_at(
            r,
            &mut out,
            Vec3::new(90.0, 0.5, CHUNK_LEN),
            Quat::IDENTITY,
            Vec3::new(0.0, -0.27, cz),
            meshes.cube,
            mats.grass,
        );
        box_at(
            r,
            &mut out,
            Vec3::new(7.6, 0.12, CHUNK_LEN),
            Quat::IDENTITY,
            Vec3::new(0.0, -0.06, cz),
            meshes.cube,
            mats.track,
        );
        for lx in [-1.2f32, 1.2] {
            box_at(
                r,
                &mut out,
                Vec3::new(0.12, 0.024, CHUNK_LEN),
                Quat::IDENTITY,
                Vec3::new(lx, 0.012, cz),
                meshes.cube,
                mats.lane,
            );
        }
    }

    // Alternating red/white kerbs along both track edges.
    for index in (current - 1)..=(current + 4) {
        let cz = -(index as f32 * CHUNK_LEN + CHUNK_LEN * 0.5);
        for (side, mat) in [
            (-1.0f32, if index % 2 == 0 { mats.curb_red } else { mats.curb_white }),
            (1.0f32, if index % 2 == 0 { mats.curb_white } else { mats.curb_red }),
        ] {
            box_at(
                r,
                &mut out,
                Vec3::new(0.5, 0.12, CHUNK_LEN),
                Quat::IDENTITY,
                Vec3::new(side * 4.05, 0.06, cz),
                meshes.cube,
                mat,
            );
        }
    }

    for index in (current - 1)..=(current + 3) {
        let Some(chunk) = sim.chunks.get(&index) else {
            continue;
        };
        for obstacle in &chunk.obstacles {
            let oz = -(index as f32 * CHUNK_LEN + obstacle.dz);
            let w = obstacle.lanes as f32 * 2.4;
            let (base_mat, cap_mat, base_h, depth) = if obstacle.top <= 1.2 {
                (mats.low, mats.low_cap, obstacle.top - 0.16, 0.5)
            } else {
                (mats.tall, mats.tall_cap, obstacle.top - 0.22, 0.62)
            };
            box_at(
                r,
                &mut out,
                Vec3::new(w, base_h, depth),
                Quat::IDENTITY,
                Vec3::new(obstacle.center_x(), base_h * 0.5, oz),
                meshes.cube,
                base_mat,
            );
            box_at(
                r,
                &mut out,
                Vec3::new(w, obstacle.top - base_h, depth + 0.07),
                Quat::IDENTITY,
                Vec3::new(obstacle.center_x(), base_h + (obstacle.top - base_h) * 0.5, oz),
                meshes.cube,
                cap_mat,
            );
        }
        for coin in &chunk.coins {
            if coin.taken {
                continue;
            }
            let cz = -(index as f32 * CHUNK_LEN + coin.dz);
            let spin = Quat::from_rotation_y(time * 2.6 + coin.dz * 1.7)
                * Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
            let bob = 0.08 * (time * 3.0 + coin.dz).sin();
            box_at(
                r,
                &mut out,
                Vec3::ONE,
                spin,
                Vec3::new(LANES[coin.lane as usize], coin.dy + bob, cz),
                meshes.coin,
                mats.coin,
            );
        }
        for decor in &chunk.decor {
            let cz = -(index as f32 * CHUNK_LEN + decor.dz);
            let rot = Quat::from_rotation_y(decor.rot);
            let s = decor.scale;
            match decor.kind {
                DecorKind::Tree => {
                    box_at(
                        r,
                        &mut out,
                        Vec3::new(0.22 * s, 1.3 * s, 0.22 * s),
                        rot,
                        Vec3::new(decor.x, 0.65 * s, cz),
                        meshes.cube,
                        mats.trunk,
                    );
                    box_at(
                        r,
                        &mut out,
                        Vec3::new(1.7 * s, 1.35 * s, 1.7 * s),
                        rot,
                        Vec3::new(decor.x, 1.8 * s, cz),
                        meshes.sphere,
                        mats.foliage,
                    );
                }
                DecorKind::Rock => {
                    box_at(
                        r,
                        &mut out,
                        Vec3::new(1.15 * s, 0.65 * s, 0.9 * s),
                        rot,
                        Vec3::new(decor.x, 0.28 * s, cz),
                        meshes.sphere,
                        mats.rock,
                    );
                }
                DecorKind::Bush => {
                    box_at(
                        r,
                        &mut out,
                        Vec3::new(1.3 * s, 0.75 * s, 1.3 * s),
                        rot,
                        Vec3::new(decor.x, 0.32 * s, cz),
                        meshes.sphere,
                        mats.bush,
                    );
                }
            }
        }
    }

    // The ball, rolling about +X (travel is toward -Z).
    let roll = Quat::from_axis_angle(Vec3::X, -sim.roll_angle);
    box_at(
        r,
        &mut out,
        Vec3::ONE,
        roll,
        sim.pos,
        meshes.sphere,
        mats.ball,
    );

    for p in &particles.items {
        let s = p.size * (p.life / p.max_life).clamp(0.15, 1.0) * 2.0;
        box_at(
            r,
            &mut out,
            Vec3::splat(s),
            Quat::IDENTITY,
            p.pos,
            meshes.cube,
            p.mat,
        );
    }

    out
}

// ---------------------------------------------------------------------------
// Persistent best (temp dir, "{dist:.1} {coins}")
// ---------------------------------------------------------------------------

fn best_path() -> std::path::PathBuf {
    std::env::temp_dir().join("redox_demo_roll_best.txt")
}

fn load_best() -> Option<(f32, u32)> {
    let text = std::fs::read_to_string(best_path()).ok()?;
    let mut parts = text.split_whitespace();
    let dist: f32 = parts.next()?.parse().ok()?;
    let coins: u32 = parts.next()?.parse().ok()?;
    Some((dist, coins))
}

fn save_best(dist: f32, coins: u32) {
    let _ = std::fs::write(best_path(), format!("{dist:.1} {coins}"));
}

// ---------------------------------------------------------------------------
// Game UI screens
// ---------------------------------------------------------------------------

const NAME_FIELD: &str = "name";

fn panel() -> Node {
    Node::column(18.0)
        .padding(36.0)
        .background(redox_ui::game::Color(12, 16, 28, 215))
        .cross_align(redox_ui::game::Align::Center)
}

fn centered(content: Node) -> Node {
    Node::stack().child(content.anchored(0.5, 0.5))
}

fn wide(button: Node) -> Node {
    button
        .width(redox_ui::game::Dim::Fixed(420.0))
        .font_size(34.0)
}

fn main_menu(best: Option<(f32, u32)>, name: &TextEditState) -> Node {
    let mut column = panel().child(
        Node::label_key("title")
            .font_size(56.0)
            .color(redox_ui::game::Color(255, 210, 90, 255)),
    );
    if let Some((dist, coins)) = best {
        column = column.child(
            Node::label_key("menu.best")
                .arg("d", &format!("{dist:.0}"))
                .arg("c", &coins.to_string()),
        );
    }
    centered(
        column
            .child(Node::label_key("menu.name").font_size(24.0))
            .child(wide(Node::text_input(NAME_FIELD, name)))
            .child(Node::spacer(0.0, 6.0))
            .child(wide(Node::button_key("play", "menu.play")))
            .child(wide(Node::button_key("lang", "menu.lang")))
            .child(wide(Node::button_key("quit", "menu.quit")))
            .child(Node::label_key("menu.hint").font_size(20.0)),
    )
}

fn pause_menu() -> Node {
    centered(
        panel()
            .child(Node::label_key("pause.title").font_size(48.0))
            .child(wide(Node::button_key("resume", "pause.resume")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

fn over_screen(sim: &Sim, best: Option<(f32, u32)>, new_record: bool) -> Node {
    let mut column = panel()
        .child(Node::label_key("over.title").font_size(48.0))
        .child(
            Node::label_key("over.dist")
                .arg("d", &format!("{:.0}", sim.distance()))
                .arg("c", &sim.coins.to_string())
                .font_size(28.0),
        );
    if new_record {
        column = column.child(
            Node::label_key("over.record")
                .color(redox_ui::game::Color(255, 210, 90, 255))
                .font_size(28.0),
        );
    } else if let Some((dist, coins)) = best {
        column = column.child(
            Node::label_key("menu.best")
                .arg("d", &format!("{dist:.0}"))
                .arg("c", &coins.to_string()),
        );
    }
    centered(
        column
            .child(wide(Node::button_key("play", "over.again")))
            .child(wide(Node::button_key("menu", "pause.menu"))),
    )
}

fn hud_screen(sim: &Sim, loc: &Localization) -> Node {
    let coins = loc.plural("hud.coins", sim.coins as i64, &[]);
    Node::stack()
        .padding(8.0)
        .child(
            Node::column(8.0)
                .padding(14.0)
                .background(redox_ui::game::Color(0, 0, 0, 120))
                .child(
                    Node::label_key("hud.dist")
                        .arg("d", &format!("{:.0}", sim.distance()))
                        .font_size(30.0),
                )
                .child(Node::label(&coins).font_size(28.0))
                .child(
                    Node::label_key("hud.speed")
                        .arg("s", &format!("{:.0}", sim.speed * 3.6))
                        .font_size(24.0),
                )
                .anchored(0.0, 0.0),
        )
        .child(
            Node::label_key("hud.hint")
                .font_size(22.0)
                .anchored(0.5, 1.0),
        )
}

// ---------------------------------------------------------------------------
// Entry point + windowed game
// ---------------------------------------------------------------------------

fn main() {
    env_logger::init();
    redox_profile::init();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--selftest") {
        std::process::exit(if selftest() { 0 } else { 1 });
    }
    if args.iter().any(|a| a == "--bench") {
        std::process::exit(if bench(&args) { 0 } else { 1 });
    }
    windowed();
}

fn windowed() {
    let config = EngineConfig {
        window_title: "RedOx — demo_roll".to_string(),
        ..Default::default()
    };
    let (event_loop, window) = create_window(&config);
    let mut ctx = pollster::block_on(RenderContext::new(
        window.clone(),
        config.wgpu_present_mode(),
    ));
    ctx.set_render_scale(config.render_scale);
    ctx.set_aa_sharp(config.aa_sharp);
    configure_renderer(&mut ctx);
    let mut ui_ctx = UiContext::new(&window, ctx.device(), ctx.surface_format());

    let meshes = make_meshes(&mut ctx);
    let mats = make_materials(&mut ctx);
    let lights = light_scene();

    let mut loc = localization();
    let mut screens = ScreenStack::default();
    screens.reset("menu", true);
    let mut focus = Focus::default();
    focus.set("play");
    let mut name_edit = TextEditState::new("");
    let mut ime_allowed = false;
    let mut best = load_best();
    let mut new_record = false;
    let mut over_shown = false;
    let mut crash_timer = 0.0f32;

    let mut sim = Sim::new();
    let mut particles = Particles::default();

    let mut input = InputState::new();
    let renderdoc = renderdoc::try_load();
    let mut capture_next = false;
    let mut cursor = (0.0f32, 0.0f32);
    let mut click = false;
    let mut activate = false;
    let mut nav: Option<Direction> = None;
    let mut escape = false;
    let mut last = Instant::now();
    let mut fps_frames: u32 = 0;
    let mut fps_time: f32 = 0.0;
    let mut fps_worst: f32 = 0.0;

    event_loop
        .run_closure(move |event, elwt| match event {
            winit::event::Event::NewEvents(_) => input.begin_frame(),
            winit::event::Event::WindowEvent { event, .. } => {
                let consumed = ui_ctx.handle_window_event(&window, &event);
                input.process_window_event(&event);
                match &event {
                    winit::event::WindowEvent::KeyboardInput { event: key, .. }
                        if key.state == ElementState::Pressed && !key.repeat =>
                    {
                        if let PhysicalKey::Code(code) = key.physical_key {
                            match code {
                                KeyCode::F9 => capture_next = true,
                                _ if name_edit.is_editing() => {
                                    let shift = input.keyboard.is_pressed(KeyCode::ShiftLeft)
                                        || input.keyboard.is_pressed(KeyCode::ShiftRight);
                                    match code {
                                        KeyCode::Enter
                                        | KeyCode::NumpadEnter
                                        | KeyCode::Escape => {
                                            let typed = input.text.take_typed();
                                            if !typed.is_empty() {
                                                name_edit.insert_text(&typed);
                                            }
                                            name_edit.set_editing(false);
                                        }
                                        KeyCode::Backspace => name_edit.backspace(),
                                        KeyCode::Delete => name_edit.delete(),
                                        KeyCode::ArrowLeft => name_edit.move_left(shift),
                                        KeyCode::ArrowRight => name_edit.move_right(shift),
                                        KeyCode::Home => name_edit.move_home(shift),
                                        KeyCode::End => name_edit.move_end(shift),
                                        KeyCode::KeyA
                                            if input.keyboard.is_pressed(KeyCode::ControlLeft)
                                                || input
                                                    .keyboard
                                                    .is_pressed(KeyCode::ControlRight) =>
                                        {
                                            input.text.take_typed();
                                            name_edit.select_all();
                                        }
                                        _ => {}
                                    }
                                }
                                KeyCode::Escape => escape = true,
                                KeyCode::Enter | KeyCode::NumpadEnter => activate = true,
                                KeyCode::Space => activate = true,
                                KeyCode::ArrowDown | KeyCode::KeyS => {
                                    nav = Some(Direction::Down)
                                }
                                KeyCode::ArrowUp | KeyCode::KeyW => nav = Some(Direction::Up),
                                KeyCode::ArrowLeft | KeyCode::KeyA => {
                                    nav = Some(Direction::Left)
                                }
                                KeyCode::ArrowRight | KeyCode::KeyD => {
                                    nav = Some(Direction::Right)
                                }
                                KeyCode::Tab => nav = Some(Direction::Next),
                                _ => {}
                            }
                        }
                    }
                    winit::event::WindowEvent::CursorMoved { position, .. } if !consumed => {
                        cursor = (position.x as f32, position.y as f32);
                    }
                    winit::event::WindowEvent::MouseInput {
                        state: ElementState::Pressed,
                        button: MouseButton::Left,
                        ..
                    } => click = true,
                    _ => {}
                }
                match event {
                    winit::event::WindowEvent::CloseRequested => elwt.exit(),
                    winit::event::WindowEvent::Resized(size) => ctx.resize(size.width, size.height),
                    winit::event::WindowEvent::RedrawRequested => {
                        let dt = last.elapsed().as_secs_f32().min(0.05);
                        last = Instant::now();
                        if std::mem::take(&mut capture_next) {
                            match &renderdoc {
                                Some(doc) => renderdoc::trigger_capture(doc),
                                None => log::warn!("renderdoc: F9 pressed but library not loaded"),
                            }
                        }
                        if name_edit.is_editing() {
                            let typed = input.text.take_typed();
                            if !typed.is_empty() {
                                name_edit.insert_text(&typed);
                            }
                            match input.text.preedit() {
                                Some(pre) => name_edit.set_preedit(&pre.text, pre.cursor),
                                None => name_edit.clear_preedit(),
                            }
                        }
                        if input.text.wants_text() != name_edit.is_editing() {
                            input.text.set_wants_text(name_edit.is_editing());
                        }
                        if ime_allowed != name_edit.is_editing() {
                            ime_allowed = name_edit.is_editing();
                            window.set_ime_allowed(ime_allowed);
                        }

                        let top = screens.top().map(|s| s.name.clone()).unwrap_or_default();
                        if std::mem::take(&mut escape) {
                            if name_edit.is_editing() {
                                name_edit.set_editing(false);
                            } else {
                                match top.as_str() {
                                    "hud" => screens.push("pause", false),
                                    "pause" => {
                                        screens.pop();
                                    }
                                    "over" => screens.reset("menu", true),
                                    _ => {}
                                }
                            }
                        }
                        let top = screens.top().map(|s| s.name.clone()).unwrap_or_default();
                        let playing = top == "hud";
                        fps_frames += 1;
                        fps_time += dt;
                        fps_worst = fps_worst.max(dt);
                        if fps_time >= 2.0 {
                            eprintln!(
                                "fps {:.1} (frame avg {:.2}ms worst {:.1}ms) screen={top} dist={:.0}",
                                fps_frames as f32 / fps_time,
                                fps_time * 1000.0 / fps_frames.max(1) as f32,
                                fps_worst * 1000.0,
                                sim.distance()
                            );
                            fps_frames = 0;
                            fps_time = 0.0;
                            fps_worst = 0.0;
                        }

                        if playing {
                            let key_steer = (input.keyboard.is_pressed(KeyCode::KeyD)
                                || input.keyboard.is_pressed(KeyCode::ArrowRight)) as i32
                                - (input.keyboard.is_pressed(KeyCode::KeyA)
                                    || input.keyboard.is_pressed(KeyCode::ArrowLeft))
                                    as i32;
                            let width = window.inner_size().width.max(1) as f32;
                            let mouse_steer =
                                ((cursor.0 / window.scale_factor() as f32) / width - 0.5) * 2.0;
                            let steer = if key_steer != 0 {
                                key_steer as f32
                            } else {
                                mouse_steer.clamp(-1.0, 1.0)
                            };
                            let jump = input.keyboard.was_pressed(KeyCode::Space)
                                || input.keyboard.was_pressed(KeyCode::KeyW)
                                || input.keyboard.was_pressed(KeyCode::ArrowUp);
                            sim.step(dt, steer, jump);
                            for event in sim.take_events() {
                                match event {
                                    SimEvent::Coin(at) => {
                                        particles.burst(at, 8, mats.spark, 3.0)
                                    }
                                    SimEvent::Crash(at) => {
                                        particles.burst(at, 26, mats.ember, 6.0)
                                    }
                                }
                            }
                            if sim.crashed {
                                crash_timer += dt;
                                if crash_timer > 0.8 && !over_shown {
                                    over_shown = true;
                                    let dist = sim.distance();
                                    new_record =
                                        best.is_none_or(|(b, _)| dist > b);
                                    if new_record {
                                        best = Some((dist, sim.coins));
                                        save_best(dist, sim.coins);
                                    }
                                    screens.push("over", false);
                                }
                            }
                        }
                        particles.update(if playing { dt } else { 0.0 });

                        let cam_pos = Vec3::new(
                            sim.pos.x * 0.55,
                            3.1 + sim.pos.y * 0.22,
                            sim.pos.z + 7.0,
                        );
                        let target = Vec3::new(sim.pos.x * 0.8, 1.1, sim.pos.z - 6.0);
                        let forward = (target - cam_pos).normalize();
                        let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, forward);
                        let speed_k = (sim.speed - START_SPEED) / (MAX_SPEED - START_SPEED);
                        let fov = 0.95 + speed_k.clamp(0.0, 1.0) * 0.16;
                        let camera = Camera::new(
                            fov,
                            ctx.config.width as f32 / ctx.config.height as f32,
                            0.1,
                            240.0,
                        );
                        ctx.camera_uniform.update(&camera, cam_pos, cam_rot);
                        ctx.update_camera_buffer();

                        let objects =
                            scene_objects(&ctx, &sim, &particles, &meshes, &mats, sim.time);
                        let fv = FrameView::new(&camera, &objects, &lights);
                        let output = match redox_render::acquire_surface_texture(ctx.surface()) {
                            Ok(o) => o,
                            Err(
                                redox_render::SurfaceError::Outdated
                                | redox_render::SurfaceError::Lost,
                            ) => {
                                let (w, h) = (ctx.config.width, ctx.config.height);
                                ctx.resize(w, h);
                                return;
                            }
                            Err(
                                redox_render::SurfaceError::Timeout
                                | redox_render::SurfaceError::Occluded,
                            ) => return,
                            Err(redox_render::SurfaceError::Validation) => {
                                elwt.exit();
                                return;
                            }
                        };
                        let view = output.texture.create_view(&Default::default());
                        ctx.render_frame_view(&fv, &view).unwrap();

                        // ── UI ──
                        let mut encoder =
                            ctx.device()
                                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                    label: Some("demo_roll_ui"),
                                });
                        ui_ctx.begin_frame(&window);
                        let points = ui_ctx.egui_ctx.content_rect();
                        let scale = UiScale::new(points.width(), points.height());
                        let painter = ui_ctx.egui_ctx.layer_painter(egui::LayerId::new(
                            egui::Order::Foreground,
                            egui::Id::new("demo_roll_ui"),
                        ));
                        let measure = egui_measure(&painter, scale);
                        let root = scale.root(0.03);
                        let mut quit = false;
                        let visible: Vec<String> =
                            screens.visible().iter().map(|s| s.name.clone()).collect();
                        for name in visible {
                            let tree = match name.as_str() {
                                "menu" => main_menu(best, &name_edit),
                                "pause" => pause_menu(),
                                "over" => over_screen(&sim, best, new_record),
                                _ => hud_screen(&sim, &loc),
                            };
                            let laid = layout_localized(&tree, root, &measure, &loc);
                            let is_top = screens.top().is_some_and(|t| t.name == name);
                            if is_top && top != "hud" {
                                let focusables = laid.focusables();
                                focus.ensure(&focusables);
                                if !name_edit.is_editing() {
                                    if let Some(direction) = nav.take() {
                                        focus.navigate(direction, &focusables);
                                    }
                                } else {
                                    nav = None;
                                }
                                let (vx, vy) = scale.to_virtual(
                                    cursor.0 / window.scale_factor() as f32,
                                    cursor.1 / window.scale_factor() as f32,
                                );
                                if let Some(id) = laid.button_at(vx, vy) {
                                    focus.set(&id);
                                }
                                let field = if top == "menu" {
                                    laid.text_input_at(vx, vy)
                                } else {
                                    None
                                };
                                if let Some(id) = &field {
                                    focus.set(id);
                                }
                                let mut field_clicked = false;
                                if field.is_some() && std::mem::take(&mut click) {
                                    name_edit.set_editing(true);
                                    field_clicked = true;
                                }
                                let chosen = if field_clicked {
                                    None
                                } else if std::mem::take(&mut click) {
                                    laid.button_at(vx, vy)
                                } else {
                                    None
                                }
                                .or_else(|| {
                                    std::mem::take(&mut activate)
                                        .then(|| focus.current().map(str::to_string))
                                        .flatten()
                                });
                                if let Some(button) = chosen {
                                    if button == NAME_FIELD {
                                        name_edit.set_editing(true);
                                    } else {
                                        match button.as_str() {
                                            "play" => {
                                                sim = Sim::new();
                                                particles.items.clear();
                                                over_shown = false;
                                                crash_timer = 0.0;
                                                new_record = false;
                                                screens.reset("hud", false);
                                            }
                                            "lang" => {
                                                let next =
                                                    if loc.language() == "ru" { "en" } else { "ru" };
                                                loc.set_language(next);
                                            }
                                            "quit" => quit = true,
                                            "resume" => {
                                                screens.pop();
                                            }
                                            "menu" => screens.reset("menu", true),
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            paint(
                                &laid,
                                &painter,
                                scale,
                                if is_top { focus.current() } else { None },
                            );
                        }
                        nav = None;
                        activate = false;
                        click = false;
                        drop(measure);
                        ui_ctx.end_frame_and_render(
                            ctx.device(),
                            ctx.queue(),
                            &mut encoder,
                            &window,
                            &view,
                            egui_wgpu::ScreenDescriptor {
                                size_in_pixels: [ctx.config.width, ctx.config.height],
                                pixels_per_point: window.scale_factor() as f32,
                            },
                        );
                        ctx.queue().submit(std::iter::once(encoder.finish()));
                        ctx.queue().present(output);
                        redox_profile::frame_mark();
                        if quit {
                            elwt.exit();
                        }
                    }
                    _ => {}
                }
            }
            winit::event::Event::AboutToWait => window.request_redraw(),
            _ => {}
        })
        .unwrap();
}

// ---------------------------------------------------------------------------
// Headless benchmark (offscreen, autopilot): the "how fast is a real game"
// probe used before launching the window.
// ---------------------------------------------------------------------------

fn bench(args: &[String]) -> bool {
    let frames: usize = args
        .iter()
        .position(|a| a == "--frames")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let (bw, bh): (u32, u32) = args
        .iter()
        .position(|a| a == "--size")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| {
            let (a, b) = v.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or((1920, 1080));

    let mut instance_desc = wgpu::InstanceDescriptor::new_without_display_handle();
    instance_desc.backends = wgpu::Backends::all();
    let instance = wgpu::Instance::new(instance_desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .expect("no GPU adapter");
    println!("bench adapter: {}", adapter.get_info().name);
    let wanted = wgpu::Features::PRIMITIVE_INDEX
        | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        | wgpu::Features::TEXTURE_COMPRESSION_BC
        | wgpu::Features::MULTI_DRAW_INDIRECT_COUNT
        | redox_render::PROFILER_FEATURES;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("demo_roll_bench"),
        required_features: adapter.features() & wanted,
        required_limits: redox_render::renderer::required_device_limits(&adapter.limits()),
        ..Default::default()
    }))
    .expect("device");

    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width: bw,
        height: bh,
        present_mode: wgpu::PresentMode::Fifo,
        alpha_mode: wgpu::CompositeAlphaMode::Auto,
        view_formats: vec![],
        desired_maximum_frame_latency: 2,
        color_space: Default::default(),
    };
    let mut renderer = Renderer::from_shared_device(device, queue, &adapter, None, config);
    renderer.set_aa_sharp(true);
    configure_renderer(&mut renderer);
    let meshes = make_meshes(&mut renderer);
    let mats = make_materials(&mut renderer);
    let lights = light_scene();

    let target = renderer.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("demo_roll_bench_target"),
        size: wgpu::Extent3d {
            width: bw,
            height: bh,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());

    let mut sim = Sim::new();
    let mut pilot = Autopilot::new();
    let mut particles = Particles::default();
    let mut times_ms: Vec<f32> = Vec::with_capacity(frames);
    let dt = 1.0 / 60.0;
    for _ in 0..frames {
        let frame_start = Instant::now();
        if sim.crashed {
            sim = Sim::new();
            particles.items.clear();
        }
        let (steer, jump) = pilot.decide(&sim);
        sim.step(dt, steer, jump);
        for event in sim.take_events() {
            match event {
                SimEvent::Coin(at) => particles.burst(at, 8, mats.spark, 3.0),
                SimEvent::Crash(at) => particles.burst(at, 26, mats.ember, 6.0),
            }
        }
        particles.update(dt);

        let cam_pos = Vec3::new(sim.pos.x * 0.55, 3.1 + sim.pos.y * 0.22, sim.pos.z + 7.0);
        let target_p = Vec3::new(sim.pos.x * 0.8, 1.1, sim.pos.z - 6.0);
        let forward = (target_p - cam_pos).normalize();
        let cam_rot = Quat::from_rotation_arc(Vec3::NEG_Z, forward);
        let speed_k = (sim.speed - START_SPEED) / (MAX_SPEED - START_SPEED);
        let fov = 0.95 + speed_k.clamp(0.0, 1.0) * 0.16;
        let camera = Camera::new(fov, bw as f32 / bh as f32, 0.1, 240.0);
        renderer.camera_uniform.update(&camera, cam_pos, cam_rot);
        renderer.update_camera_buffer();
        let objects = scene_objects(&renderer, &sim, &particles, &meshes, &mats, sim.time);
        let fv = FrameView::new(&camera, &objects, &lights);
        renderer.render_frame_view(&fv, &view).expect("bench render");
        let _ = renderer.device.poll(wgpu::PollType::wait_indefinitely());
        times_ms.push(frame_start.elapsed().as_secs_f32() * 1000.0);
    }

    times_ms.sort_by(|a, b| a.total_cmp(b));
    let n = times_ms.len();
    let avg = times_ms.iter().sum::<f32>() / n as f32;
    let p50 = times_ms[n / 2];
    let p95 = times_ms[(n as f32 * 0.95) as usize].min(times_ms[n - 1]);
    println!(
        "bench {}x{} frames={} avg={avg:.2}ms p50={p50:.2}ms p95={p95:.2}ms fps={:.1} distance={:.0}m coins={} crashed={} objects~{}",
        bw,
        bh,
        n,
        1000.0 / avg,
        sim.distance(),
        sim.coins,
        sim.crashed,
        scene_objects(&renderer, &sim, &particles, &meshes, &mats, sim.time).len()
    );
    println!("gpu: {}", renderer.gpu_profiler.report());
    true
}
