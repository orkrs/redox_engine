use std::collections::BTreeMap;
use redox_math::Vec3;

pub(crate) const CHUNK_LEN: f32 = 24.0;
pub(crate) const LANES: [f32; 3] = [-2.4, 0.0, 2.4];
pub(crate) const BALL_R: f32 = 0.5;
pub(crate) const TRACK_HALF: f32 = 3.3;
pub(crate) const START_SPEED: f32 = 8.0;
pub(crate) const MAX_SPEED: f32 = 26.0;
pub(crate) const GRAVITY: f32 = 26.0;
pub(crate) const JUMP_VELOCITY: f32 = 10.5;
pub(crate) const COIN_SCORE: u32 = 25;

/// SplitMix64 stream for chunk generation (deterministic per chunk index).
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n.max(1)
    }
    pub(crate) fn f32_range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * (self.next_u64() % 10_000) as f32 / 10_000.0
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Obstacle {
    /// First lane covered (0..2); `lanes` counts covered lanes from here.
    pub(crate) lane: u8,
    pub(crate) lanes: u8,
    /// Distance into the chunk (metres from its near edge, along -Z).
    pub(crate) dz: f32,
    /// Top height: low barriers (~0.9) can be jumped, tall ones (2.3) cannot.
    pub(crate) top: f32,
    /// Lateral swing amplitude in metres (0 = static). Tall singles may
    /// sweep side to side; the effective centre oscillates with time.
    pub(crate) swing: f32,
}

impl Obstacle {
    pub(crate) fn center_x(&self) -> f32 {
        LANES[self.lane as usize] + (self.lanes as f32 - 1.0) * 1.2
    }
    pub(crate) fn eff_center_x(&self, time: f32) -> f32 {
        self.center_x() + (time * 1.35 + self.dz * 0.7).sin() * self.swing
    }
    pub(crate) fn half_width(&self) -> f32 {
        self.lanes as f32 * 1.2
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Coin {
    pub(crate) lane: u8,
    pub(crate) dz: f32,
    pub(crate) dy: f32,
    pub(crate) taken: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Pad {
    pub(crate) lane: u8,
    pub(crate) dz: f32,
    pub(crate) taken: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct MagnetPickup {
    pub(crate) lane: u8,
    pub(crate) dz: f32,
    pub(crate) taken: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DecorKind {
    Tree,
    Rock,
    Bush,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Decor {
    pub(crate) x: f32,
    pub(crate) dz: f32,
    pub(crate) kind: DecorKind,
    pub(crate) scale: f32,
    pub(crate) rot: f32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Chunk {
    pub(crate) obstacles: Vec<Obstacle>,
    pub(crate) coins: Vec<Coin>,
    pub(crate) pads: Vec<Pad>,
    pub(crate) magnets: Vec<MagnetPickup>,
    pub(crate) decor: Vec<Decor>,
}

pub(crate) fn gen_chunk(index: i32) -> Chunk {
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
                        swing: 0.0,
                    });
                }
            }
        } else if roll < wall_chance + 0.35 {
            chunk.obstacles.push(Obstacle {
                lane: rng.below(3) as u8,
                lanes: 1,
                dz,
                top: 2.3,
                swing: if rng.below(100) < 35 { 0.7 } else { 0.0 },
            });
        } else {
            let lane = rng.below(3) as u8;
            chunk.obstacles.push(Obstacle {
                lane,
                lanes: 1,
                dz,
                top: 0.9,
                swing: 0.0,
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
        if rng.below(100) < 16 {
            chunk.pads.push(Pad {
                lane: rng.below(3) as u8,
                dz,
                taken: false,
            });
        }
        if rng.below(100) < 7 {
            chunk.magnets.push(MagnetPickup {
                lane: rng.below(3) as u8,
                dz,
                taken: false,
            });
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
pub(crate) enum SimEvent {
    Coin(Vec3),
    Crash(Vec3),
    Boost(Vec3),
    Magnet(Vec3),
    NearMiss(Vec3),
}

/// Tunable run parameters (shop upgrades modify these; the headless
/// probes use the defaults).
#[derive(Clone, Copy)]
pub(crate) struct SimConfig {
    pub(crate) magnet_duration: f32,
    pub(crate) coin_score: u32,
    pub(crate) near_score: u32,
    pub(crate) start_speed: f32,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            magnet_duration: 6.0,
            coin_score: COIN_SCORE,
            near_score: 15,
            start_speed: START_SPEED,
        }
    }
}

/// Pure endless-runner simulation: no rendering types, no ECS — deterministic
/// from (seed, inputs), shared by the windowed game, `--selftest` and `--bench`.
#[derive(Clone)]
pub(crate) struct Sim {
    pub(crate) pos: Vec3,
    pub(crate) vx: f32,
    pub(crate) vy: f32,
    pub(crate) grounded: bool,
    pub(crate) speed: f32,
    pub(crate) time: f32,
    pub(crate) roll_angle: f32,
    pub(crate) coins: u32,
    pub(crate) magnet_timer: f32,
    pub(crate) near_misses: u32,
    pub(crate) boosts: u32,
    pub(crate) magnets_taken: u32,
    pub(crate) crashed: bool,
    pub(crate) config: SimConfig,
    pub(crate) chunks: BTreeMap<i32, Chunk>,
    pub(crate) next_chunk: i32,
    pub(crate) events: Vec<SimEvent>,
}

impl Sim {
    pub(crate) fn new() -> Self {
        Self::with_config(SimConfig::default())
    }

    pub(crate) fn with_config(config: SimConfig) -> Self {
        let mut sim = Self {
            pos: Vec3::new(0.0, BALL_R, 0.0),
            vx: 0.0,
            vy: 0.0,
            grounded: true,
            speed: START_SPEED,
            time: 0.0,
            roll_angle: 0.0,
            coins: 0,
            magnet_timer: 0.0,
            near_misses: 0,
            boosts: 0,
            magnets_taken: 0,
            crashed: false,
            config,
            chunks: BTreeMap::new(),
            next_chunk: 0,
            events: Vec::new(),
        };
        sim.ensure_chunks();
        sim
    }

    pub(crate) fn distance(&self) -> f32 {
        -self.pos.z
    }

    pub(crate) fn score(&self) -> u32 {
        self.distance() as u32
            + self.coins * self.config.coin_score
            + self.near_misses * self.config.near_score
    }

    pub(crate) fn chunk_index_at(&self, z: f32) -> i32 {
        ((-z) / CHUNK_LEN).floor() as i32
    }

    pub(crate) fn ensure_chunks(&mut self) {
        let current = self.chunk_index_at(self.pos.z);
        while self.next_chunk <= current + 5 {
            let index = self.next_chunk;
            self.chunks.insert(index, gen_chunk(index));
            self.next_chunk += 1;
        }
        self.chunks.retain(|&index, _| index >= current - 1);
    }

    /// One fixed step. `steer` in [-1, 1] (full left/right), `jump` edge-triggered.
    pub(crate) fn step(&mut self, dt: f32, steer: f32, jump: bool) {
        if self.crashed {
            return;
        }
        self.time += dt;
        self.speed = (self.config.start_speed + self.time * 0.18).min(MAX_SPEED);
        self.magnet_timer = (self.magnet_timer - dt).max(0.0);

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

    pub(crate) fn check_collisions(&mut self, prev_z: f32) {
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
                let cx = obstacle.eff_center_x(self.time);
                let lat_dist = (self.pos.x - cx).abs();
                let vert_gap = (self.pos.y - BALL_R) - obstacle.top;
                let lateral = lat_dist < obstacle.half_width() + BALL_R * 0.7;
                if lateral && vert_gap < 0.0 {
                    self.crashed = true;
                    self.events.push(SimEvent::Crash(self.pos));
                    return;
                }
                // Cleared it — reward genuinely close passes.
                let clearance =
                    (lat_dist - (obstacle.half_width() + BALL_R * 0.7)).max(vert_gap);
                if clearance >= 0.0 && clearance < 0.45 {
                    self.near_misses += 1;
                    self.events.push(SimEvent::NearMiss(self.pos));
                }
            }
            if self.pos.y < BALL_R + 0.9 {
                for pad in &mut chunk.pads {
                    if pad.taken {
                        continue;
                    }
                    let pz = -(index as f32 * CHUNK_LEN + pad.dz);
                    if prev_z > pz
                        && self.pos.z <= pz
                        && (self.pos.x - LANES[pad.lane as usize]).abs() < 1.1
                    {
                        pad.taken = true;
                        self.vy = 13.5;
                        self.grounded = false;
                        self.boosts += 1;
                        self.events.push(SimEvent::Boost(self.pos));
                    }
                }
            }
            for pickup in &mut chunk.magnets {
                if pickup.taken {
                    continue;
                }
                let pz = -(index as f32 * CHUNK_LEN + pickup.dz);
                if (self.pos.z - pz).abs() < 0.95
                    && (self.pos.x - LANES[pickup.lane as usize]).abs() < 1.0
                {
                    pickup.taken = true;
                    self.magnet_timer = self.config.magnet_duration;
                    self.magnets_taken += 1;
                    self.events.push(SimEvent::Magnet(self.pos));
                }
            }
            for coin in &mut chunk.coins {
                if coin.taken {
                    continue;
                }
                let cz = -(index as f32 * CHUNK_LEN + coin.dz);
                let (x_rad, y_rad) = if self.magnet_timer > 0.0 {
                    (2.3, 1.7)
                } else {
                    (0.95, 1.15)
                };
                if (self.pos.z - cz).abs() < 0.95
                    && (self.pos.x - LANES[coin.lane as usize]).abs() < x_rad
                    && (self.pos.y - coin.dy).abs() < y_rad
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

    pub(crate) fn take_events(&mut self) -> Vec<SimEvent> {
        std::mem::take(&mut self.events)
    }
}

/// Rollout policy: steer to `lane`, jump low barriers covering the predicted
/// position at the barrier plane when within `jump_ahead` seconds of it.
pub(crate) fn rollout_policy(sim: &Sim, lane: usize, jump_ahead: f32) -> (f32, bool) {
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
                if (x_at_plane - obstacle.eff_center_x(sim.time)).abs() < obstacle.half_width() + 0.45 {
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
pub(crate) struct Autopilot {
    pub(crate) lane: usize,
    pub(crate) jump_ahead: f32,
    pub(crate) ticks_left: u32,
}

impl Autopilot {
    pub(crate) fn new() -> Self {
        Self {
            lane: 1,
            jump_ahead: 0.30,
            ticks_left: 0,
        }
    }

    pub(crate) fn decide(&mut self, sim: &Sim) -> (f32, bool) {
        if self.ticks_left == 0 {
            self.replan(sim);
            self.ticks_left = 6;
        }
        self.ticks_left -= 1;
        rollout_policy(sim, self.lane, self.jump_ahead)
    }

    pub(crate) fn replan(&mut self, sim: &Sim) {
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

pub(crate) fn selftest() -> bool {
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
        "selftest: distance={:.1}m coins={} near={} boosts={} magnets={} crashed={} -> {}",
        sim.distance(),
        sim.coins,
        sim.near_misses,
        sim.boosts,
        sim.magnets_taken,
        sim.crashed,
        if ok { "PASS" } else { "FAIL" }
    );
    ok
}

// ---------------------------------------------------------------------------
