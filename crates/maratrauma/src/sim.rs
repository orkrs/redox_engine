//! Deterministic submarine simulation: compartments with water/oxygen/fire,
//! power grid, reactor, crew AI, creatures, crafting, missions. No rendering
//! types — shared by the windowed game, `--selftest`, `--bench` and `--shot`.

use redox_math::Vec3;

/// Compartment x-boundaries (bow is +X, airlock at the bow end).
pub(crate) const COMP_BOUNDS: [f32; 7] = [-18.0, -12.0, -6.0, 0.0, 6.0, 12.0, 18.0];
pub(crate) const COMP_COUNT: usize = 6;
pub(crate) const SUB_HALF_Z: f32 = 3.3;
pub(crate) const COMP_HEIGHT: f32 = 2.7;
pub(crate) const AIRLOCK_OUT: Vec3 = Vec3::new(19.2, 1.5, 0.0);
pub(crate) const CRUSH_DEPTH: f32 = 230.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Role {
    Captain,
    Engineer,
    Mechanic,
    Medic,
    Security,
}

impl Role {
    pub(crate) fn name_key(self) -> &'static str {
        match self {
            Role::Captain => "role.captain",
            Role::Engineer => "role.engineer",
            Role::Mechanic => "role.mechanic",
            Role::Medic => "role.medic",
            Role::Security => "role.security",
        }
    }
    pub(crate) fn suit_color(self) -> Vec3 {
        match self {
            Role::Captain => Vec3::new(0.85, 0.65, 0.15),
            Role::Engineer => Vec3::new(0.85, 0.45, 0.10),
            Role::Mechanic => Vec3::new(0.30, 0.55, 0.85),
            Role::Medic => Vec3::new(0.90, 0.90, 0.88),
            Role::Security => Vec3::new(0.45, 0.20, 0.55),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum DeviceKind {
    Reactor,
    Battery,
    Engine,
    OxygenGen,
    Pump,
    Fabricator,
    MedStation,
    Helm,
    Turret,
}

impl DeviceKind {
    pub(crate) fn name_key(self) -> &'static str {
        match self {
            DeviceKind::Reactor => "dev.reactor",
            DeviceKind::Battery => "dev.battery",
            DeviceKind::Engine => "dev.engine",
            DeviceKind::OxygenGen => "dev.oxygen",
            DeviceKind::Pump => "dev.pump",
            DeviceKind::Fabricator => "dev.fabricator",
            DeviceKind::MedStation => "dev.medstation",
            DeviceKind::Helm => "dev.helm",
            DeviceKind::Turret => "dev.turret",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Device {
    pub(crate) kind: DeviceKind,
    pub(crate) comp: usize,
    pub(crate) health: f32,
    pub(crate) on: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Compartment {
    pub(crate) water: f32,
    pub(crate) oxygen: f32,
    pub(crate) fire: f32,
    pub(crate) pump_on: bool,
    pub(crate) burned_breach_done: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Breach {
    pub(crate) comp: usize,
    pub(crate) severity: f32,
    pub(crate) patched: bool,
    pub(crate) pos: Vec3,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Task {
    Idle,
    GoTo(f32),
    Patch(usize),
    Repair(usize),
    Extinguish(usize),
    Treat(usize),
    Work(usize),
    ManTurret,
    Mine,
    ReturnInside,
}

#[derive(Clone, Debug)]
pub(crate) struct Crew {
    pub(crate) name: String,
    pub(crate) role: Role,
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) yaw: f32,
    pub(crate) hp: f32,
    pub(crate) o2_meter: f32,
    pub(crate) bleeding: bool,
    pub(crate) alive: bool,
    pub(crate) outside: bool,
    pub(crate) out_pos: Vec3,
    pub(crate) tank: f32,
    pub(crate) task: Task,
    pub(crate) skill: f32,
    pub(crate) work_t: f32,
}

impl Crew {
    pub(crate) fn comp(&self) -> usize {
        comp_at(self.x)
    }
    pub(crate) fn body_pos(&self) -> Vec3 {
        if self.outside {
            self.out_pos
        } else {
            Vec3::new(self.x, 1.0, self.z)
        }
    }
    pub(crate) fn eye_pos(&self) -> Vec3 {
        if self.outside {
            self.out_pos + Vec3::new(0.0, 0.35, 0.0)
        } else {
            Vec3::new(self.x, 1.62, self.z)
        }
    }
}

pub(crate) fn comp_at(x: f32) -> usize {
    for i in 0..COMP_COUNT {
        if x < COMP_BOUNDS[i + 1] {
            return i;
        }
    }
    COMP_COUNT - 1
}

pub(crate) fn comp_center(comp: usize) -> f32 {
    (COMP_BOUNDS[comp] + COMP_BOUNDS[comp + 1]) * 0.5
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CreatureKind {
    Crawler,
    Spitter,
    Raptor,
}

impl CreatureKind {
    pub(crate) fn radius(self) -> f32 {
        match self {
            CreatureKind::Crawler => 0.55,
            CreatureKind::Spitter => 1.1,
            CreatureKind::Raptor => 1.6,
        }
    }
    pub(crate) fn max_hp(self) -> f32 {
        match self {
            CreatureKind::Crawler => 30.0,
            CreatureKind::Spitter => 70.0,
            CreatureKind::Raptor => 240.0,
        }
    }
    pub(crate) fn loot_minerals(self) -> u32 {
        match self {
            CreatureKind::Crawler => 2,
            CreatureKind::Spitter => 3,
            CreatureKind::Raptor => 6,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Creature {
    pub(crate) kind: CreatureKind,
    pub(crate) pos: Vec3,
    pub(crate) hp: f32,
    pub(crate) cooldown: f32,
    pub(crate) seed: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct MineralNode {
    pub(crate) pos: Vec3,
    pub(crate) amount: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Stores {
    pub(crate) scrap: u32,
    pub(crate) copper: u32,
    pub(crate) minerals: u32,
    pub(crate) fuel_rods: u32,
    pub(crate) ammo: u32,
    pub(crate) bandages: u32,
    pub(crate) o2_tanks: u32,
    pub(crate) weld_fuel: u32,
    pub(crate) medkits: u32,
    pub(crate) cargo: u32,
}

#[derive(Clone, Copy)]
pub(crate) struct Recipe {
    pub(crate) name_key: &'static str,
    pub(crate) scrap: u32,
    pub(crate) copper: u32,
    pub(crate) minerals: u32,
    pub(crate) bandages: u32,
    pub(crate) time: f32,
}

pub(crate) const RECIPES: [Recipe; 6] = [
    // O2 tank
    Recipe { name_key: "rec.o2tank", scrap: 2, copper: 0, minerals: 0, bandages: 0, time: 3.0 },
    // Bandages x2
    Recipe { name_key: "rec.bandage", scrap: 0, copper: 0, minerals: 1, bandages: 0, time: 2.0 },
    // Ammo x30
    Recipe { name_key: "rec.ammo", scrap: 1, copper: 1, minerals: 0, bandages: 0, time: 3.0 },
    // Fuel rod
    Recipe { name_key: "rec.fuelrod", scrap: 0, copper: 1, minerals: 2, bandages: 0, time: 4.0 },
    // Welding fuel x2
    Recipe { name_key: "rec.weldfuel", scrap: 0, copper: 0, minerals: 1, bandages: 0, time: 2.0 },
    // Medkit
    Recipe { name_key: "rec.medkit", scrap: 0, copper: 0, minerals: 1, bandages: 1, time: 3.0 },
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Leg {
    Prep,
    CargoRun,
    Mining,
    Nest,
    FinalRun,
    Done,
}

#[derive(Clone, Debug)]
pub(crate) struct Mission {
    pub(crate) leg: Leg,
    pub(crate) route_remaining: f32,
    pub(crate) samples: u32,
    pub(crate) nest_killed: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum SimEvent {
    Breach(usize),
    Fire(usize),
    Ram,
    Death(usize),
    CreatureDeath(Vec3),
    Mine(Vec3),
    CraftDone(usize),
    MissionAdvance(Leg),
    Victory,
    Defeat,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum HoldAction {
    None,
    Patch,
    Extinguish,
    Repair,
    Treat,
    Mine,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct InputFrame {
    pub(crate) move_dir: Vec3,
    pub(crate) sprint: bool,
    pub(crate) hold: HoldAction,
    pub(crate) fire: bool,
    pub(crate) switch: bool,
}

impl Default for InputFrame {
    fn default() -> Self {
        Self {
            move_dir: Vec3::ZERO,
            sprint: false,
            hold: HoldAction::None,
            fire: false,
            switch: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Interact {
    None,
    Station(DeviceKind),
    Door(usize),
    Airlock,
    Breach(usize),
    Fire(usize),
    Device(usize),
    Crew(usize),
    Node(usize),
}

pub(crate) struct Sim {
    pub(crate) time: f32,
    pub(crate) depth: f32,
    pub(crate) helm_throttle: f32,
    pub(crate) ballast_trim: f32,
    pub(crate) speed: f32,
    pub(crate) reactor_throttle: f32,
    pub(crate) reactor_auto: bool,
    pub(crate) reactor_heat: f32,
    pub(crate) rod_charge: f32,
    pub(crate) battery_charge: f32,
    pub(crate) brownout: f32,
    pub(crate) sonar_timer: f32,
    pub(crate) compartments: Vec<Compartment>,
    pub(crate) devices: Vec<Device>,
    pub(crate) doors: [bool; 5],
    pub(crate) breaches: Vec<Breach>,
    pub(crate) hull: f32,
    pub(crate) crew: Vec<Crew>,
    pub(crate) player_id: usize,
    pub(crate) ai_all: bool,
    pub(crate) bots_enabled: bool,
    pub(crate) creatures: Vec<Creature>,
    pub(crate) nodes: Vec<MineralNode>,
    pub(crate) stores: Stores,
    pub(crate) mission: Mission,
    pub(crate) craft: Option<(usize, f32, usize)>,
    pub(crate) ammo_acc: f32,
    pub(crate) events: Vec<SimEvent>,
    pub(crate) shake: f32,
    pub(crate) muzzle: f32,
    pub(crate) run_marks: u32,
    pub(crate) kills: u32,
    pub(crate) over: bool,
    pub(crate) won: bool,
    pub(crate) ev_ram: bool,
    pub(crate) ev_board: bool,
    pub(crate) ev_ram2: bool,
    pub(crate) ev_board2: bool,
    director_t: f32,
}

fn hash01(seed: f32) -> f32 {
    let v = (seed * 43758.5453).sin().abs();
    v - v.floor()
}

impl Sim {
    pub(crate) fn new() -> Self {
        let devices = vec![
            Device { kind: DeviceKind::Reactor, comp: 0, health: 1.0, on: true },
            Device { kind: DeviceKind::Battery, comp: 0, health: 1.0, on: true },
            Device { kind: DeviceKind::Engine, comp: 1, health: 1.0, on: true },
            Device { kind: DeviceKind::OxygenGen, comp: 1, health: 1.0, on: true },
            Device { kind: DeviceKind::Pump, comp: 1, health: 1.0, on: true },
            Device { kind: DeviceKind::Fabricator, comp: 2, health: 1.0, on: true },
            Device { kind: DeviceKind::MedStation, comp: 3, health: 1.0, on: true },
            Device { kind: DeviceKind::Helm, comp: 4, health: 1.0, on: true },
            Device { kind: DeviceKind::Turret, comp: 5, health: 1.0, on: true },
        ];
        let mk = |name: &str, role: Role, x: f32| Crew {
            name: name.to_string(),
            role,
            x,
            z: 0.0,
            yaw: 0.0,
            hp: 100.0,
            o2_meter: 100.0,
            bleeding: false,
            alive: true,
            outside: false,
            out_pos: Vec3::ZERO,
            tank: 0.0,
            task: Task::Idle,
            skill: 0.35,
            work_t: 0.0,
        };
        let crew = vec![
            mk("Капитан", Role::Captain, 9.0),
            mk("Инженер", Role::Engineer, -15.0),
            mk("Механик", Role::Mechanic, -3.0),
            mk("Медик", Role::Medic, 3.0),
            mk("Охрана", Role::Security, 15.0),
        ];
        let nodes = (0..5)
            .map(|i| MineralNode {
                pos: Vec3::new(28.0 + i as f32 * 4.0, -1.0 + (i % 3) as f32, -10.0 + i as f32 * 5.0),
                amount: 3,
            })
            .collect();
        Self {
            time: 0.0,
            depth: 45.0,
            helm_throttle: 0.0,
            ballast_trim: 0.0,
            speed: 0.0,
            reactor_throttle: 0.5,
            reactor_auto: true,
            reactor_heat: 0.3,
            rod_charge: 0.8,
            battery_charge: 70.0,
            brownout: 1.0,
            sonar_timer: 0.0,
            compartments: (0..COMP_COUNT)
                .map(|_| Compartment {
                    water: 0.0,
                    oxygen: 0.85,
                    fire: 0.0,
                    pump_on: true,
                    burned_breach_done: false,
                })
                .collect(),
            devices,
            doors: [true; 5],
            breaches: Vec::new(),
            hull: 1.0,
            crew,
            player_id: 0,
            ai_all: false,
            bots_enabled: true,
            creatures: Vec::new(),
            nodes,
            stores: Stores {
                scrap: 6,
                copper: 2,
                minerals: 0,
                fuel_rods: 2,
                ammo: 120,
                bandages: 4,
                o2_tanks: 3,
                weld_fuel: 4,
                medkits: 1,
                cargo: 1,
            },
            mission: Mission {
                leg: Leg::Prep,
                route_remaining: 0.0,
                samples: 0,
                nest_killed: 0,
            },
            craft: None,
            ammo_acc: 0.0,
            events: Vec::new(),
            shake: 0.0,
            muzzle: 0.0,
            run_marks: 0,
            kills: 0,
            over: false,
            won: false,
            ev_ram: false,
            ev_board: false,
            ev_ram2: false,
            ev_board2: false,
            director_t: 20.0,
        }
    }

    pub(crate) fn device(&self, kind: DeviceKind) -> usize {
        self.devices
            .iter()
            .position(|d| d.kind == kind)
            .expect("device exists")
    }

    pub(crate) fn device_health(&self, kind: DeviceKind) -> f32 {
        self.devices[self.device(kind)].health
    }

    pub(crate) fn total_water(&self) -> f32 {
        self.compartments.iter().map(|c| c.water).sum::<f32>() / COMP_COUNT as f32
    }

    pub(crate) fn any_alive(&self) -> bool {
        self.crew.iter().any(|c| c.alive)
    }

    pub(crate) fn turret_manned(&self) -> bool {
        self.crew.iter().enumerate().any(|(i, c)| {
            c.alive
                && !c.outside
                && c.comp() == 5
                && (c.task == Task::ManTurret
                    || c.role == Role::Security
                    || i == self.player_id)
        })
    }

    pub(crate) fn device_pos(&self, dev_idx: usize) -> Vec3 {
        let d = &self.devices[dev_idx];
        let slot = (dev_idx % 3) as f32 - 1.0;
        Vec3::new(comp_center(d.comp) + slot * 1.6, 1.2, -2.9)
    }

    pub(crate) fn breach_pos(comp: usize, seed: f32) -> Vec3 {
        let x = COMP_BOUNDS[comp] + 1.0 + hash01(seed) * (COMP_BOUNDS[comp + 1] - COMP_BOUNDS[comp] - 2.0);
        let z = if hash01(seed + 7.0) > 0.5 { SUB_HALF_Z } else { -SUB_HALF_Z };
        Vec3::new(x, 1.1 + hash01(seed + 3.0) * 0.8, z)
    }

    pub(crate) fn add_breach(&mut self, comp: usize, severity: f32) {
        let seed = self.time * 1.37 + comp as f32 * 13.7 + self.breaches.len() as f32;
        self.breaches.push(Breach {
            comp,
            severity,
            patched: false,
            pos: Self::breach_pos(comp, seed),
        });
        self.events.push(SimEvent::Breach(comp));
    }

    /// Move an inside crew member with door/divider collision. `dx`,`dz` are
    /// already scaled by dt*speed. Returns true when the target was reached
    /// within eps (used by bots with 1D targets: dz = 0).
    pub(crate) fn move_inside(&mut self, idx: usize, dx: f32, dz: f32) -> bool {
        let (ox, oz) = {
            let c = &self.crew[idx];
            (c.x, c.z)
        };
        let mut nx = (ox + dx).clamp(COMP_BOUNDS[0] + 0.4, COMP_BOUNDS[COMP_COUNT] - 0.4);
        let nz = (oz + dz).clamp(-SUB_HALF_Z, SUB_HALF_Z);
        for i in 0..5 {
            let xb = COMP_BOUNDS[i + 1];
            let crossed = (ox < xb) != (nx < xb);
            if crossed && !self.doors[i] {
                nx = ox;
                break;
            }
        }
        let c = &mut self.crew[idx];
        let dist = ((nx - ox) * (nx - ox) + (nz - oz) * (nz - oz)).sqrt();
        c.x = nx;
        c.z = nz;
        if dist > 0.001 {
            c.yaw = dz.atan2(dx);
        }
        dist < 0.05
    }

    pub(crate) fn toggle_door(&mut self, divider: usize) {
        if divider < 5 {
            self.doors[divider] = !self.doors[divider];
        }
    }

    pub(crate) fn toggle_airlock(&mut self, idx: usize) {
        let c = &mut self.crew[idx];
        if !c.outside {
            if self.stores.o2_tanks > 0 {
                self.stores.o2_tanks -= 1;
                c.tank = 100.0;
            } else {
                c.tank = c.tank.max(25.0);
            }
            c.outside = true;
            c.out_pos = Vec3::new(AIRLOCK_OUT.x, AIRLOCK_OUT.y, c.z.clamp(-2.0, 2.0));
            c.task = Task::Idle;
        } else if c.out_pos.distance(AIRLOCK_OUT) < 3.0 {
            c.outside = false;
            c.x = 16.5;
            c.z = c.out_pos.z.clamp(-SUB_HALF_Z, SUB_HALF_Z);
            c.task = Task::Idle;
        }
    }

    pub(crate) fn install_rod(&mut self, _crew: usize) -> bool {
        if self.rod_charge > 0.05 || self.stores.fuel_rods == 0 {
            return false;
        }
        self.stores.fuel_rods -= 1;
        self.rod_charge = 1.0;
        true
    }

    pub(crate) fn sonar_ping(&mut self) {
        self.sonar_timer = 2.0;
    }

    pub(crate) fn start_craft(&mut self, crew_idx: usize, recipe: usize) -> bool {
        if self.craft.is_some() || recipe >= RECIPES.len() {
            return false;
        }
        let r = &RECIPES[recipe];
        if self.crew[crew_idx].comp() != 2
            || self.stores.scrap < r.scrap
            || self.stores.copper < r.copper
            || self.stores.minerals < r.minerals
            || self.stores.bandages < r.bandages
        {
            return false;
        }
        self.stores.scrap -= r.scrap;
        self.stores.copper -= r.copper;
        self.stores.minerals -= r.minerals;
        self.stores.bandages -= r.bandages;
        self.craft = Some((recipe, r.time, crew_idx));
        true
    }

    pub(crate) fn deconstruct_ammo(&mut self) -> bool {
        if self.stores.ammo < 10 {
            return false;
        }
        self.stores.ammo -= 10;
        self.stores.scrap += 1;
        true
    }

    fn apply_craft_output(&mut self, recipe: usize) {
        match recipe {
            0 => self.stores.o2_tanks += 1,
            1 => self.stores.bandages += 2,
            2 => self.stores.ammo += 30,
            3 => self.stores.fuel_rods += 1,
            4 => self.stores.weld_fuel += 2,
            5 => self.stores.medkits += 1,
            _ => {}
        }
        self.events.push(SimEvent::CraftDone(recipe));
    }

    pub(crate) fn patch_breach(&mut self, crew_idx: usize, breach_idx: usize, dt: f32) {
        let Some(b) = self.breaches.get_mut(breach_idx) else {
            return;
        };
        if b.patched {
            return;
        }
        let skill = self.crew[crew_idx].skill;
        let fueled = self.stores.weld_fuel > 0;
        if fueled {
            self.stores.weld_fuel = (self.stores.weld_fuel as f32 - dt * 0.08).max(0.0) as u32;
        }
        let rate = (0.22 + 0.5 * skill) * if fueled { 1.0 } else { 0.35 };
        b.severity -= rate * dt;
        if b.severity <= 0.0 {
            b.patched = true;
            b.severity = 0.0;
            self.crew[crew_idx].skill = (self.crew[crew_idx].skill + dt * 0.004).min(1.0);
        }
    }

    pub(crate) fn repair_device(&mut self, crew_idx: usize, dev_idx: usize, dt: f32) {
        let skill = self.crew[crew_idx].skill;
        let d = &mut self.devices[dev_idx];
        d.health = (d.health + dt * 0.10 * (0.6 + skill)).min(1.0);
        if d.health > 0.5 {
            self.crew[crew_idx].skill = (skill + dt * 0.003).min(1.0);
        }
    }

    pub(crate) fn extinguish(&mut self, crew_idx: usize, comp: usize, dt: f32) {
        let skill = self.crew[crew_idx].skill;
        let c = &mut self.compartments[comp];
        c.fire = (c.fire - dt * 0.30 * (0.7 + 0.6 * skill)).max(0.0);
        if c.fire <= 0.01 {
            c.fire = 0.0;
            c.burned_breach_done = false;
        }
    }

    pub(crate) fn treat(&mut self, medic_idx: usize, target_idx: usize, dt: f32) {
        let skill = self.crew[medic_idx].skill;
        let t = &mut self.crew[target_idx];
        t.bleeding = false;
        t.hp = (t.hp + dt * (3.0 + 5.0 * skill)).min(100.0);
        self.crew[medic_idx].skill = (skill + dt * 0.003).min(1.0);
    }

    pub(crate) fn mine_node(&mut self, crew_idx: usize, node_idx: usize, dt: f32) {
        let crew = &mut self.crew[crew_idx];
        crew.work_t += dt;
        if crew.work_t >= 2.0 {
            crew.work_t = 0.0;
            let node = &mut self.nodes[node_idx];
            if node.amount > 0 {
                node.amount -= 1;
                self.stores.minerals += 2;
                self.stores.copper += 1;
                self.mission.samples += 1;
                self.events.push(SimEvent::Mine(node.pos));
            }
        }
    }

    pub(crate) fn damage_creature(&mut self, idx: usize, dmg: f32) {
        let Some(c) = self.creatures.get_mut(idx) else {
            return;
        };
        c.hp -= dmg;
        if c.hp <= 0.0 && c.hp + dmg > 0.0 {
            self.kills += 1;
            self.stores.minerals += c.loot_minerals_copy();
            self.events.push(SimEvent::CreatureDeath(c.pos));
            if c.kind == CreatureKind::Spitter {
                self.mission.nest_killed += 1;
            }
        }
    }

    pub(crate) fn player_fire(&mut self, origin: Vec3, dir: Vec3) -> bool {
        if self.stores.ammo == 0 {
            return false;
        }
        self.stores.ammo -= 1;
        self.muzzle = 0.06;
        let dir = dir.normalize();
        let mut best: Option<(usize, f32)> = None;
        for (i, c) in self.creatures.iter().enumerate() {
            let to = c.pos - origin;
            let t = to.dot(dir);
            if t < 0.5 || t > 60.0 {
                continue;
            }
            let closest = origin + dir * t;
            let miss = (c.pos - closest).length();
            if miss < c.kind.radius() + 0.3 && best.is_none_or(|(_, bt)| t < bt) {
                best = Some((i, t));
            }
        }
        if let Some((i, _)) = best {
            self.damage_creature(i, 26.0);
            true
        } else {
            false
        }
    }

    pub(crate) fn switch_player(&mut self) {
        let n = self.crew.len();
        for k in 1..=n {
            let i = (self.player_id + k) % n;
            if self.crew[i].alive {
                self.player_id = i;
                self.crew[i].task = Task::Idle;
                return;
            }
        }
    }

    pub(crate) fn nearest_interaction(&self, crew_idx: usize, facing: Vec3) -> Interact {
        let crew = &self.crew[crew_idx];
        let facing = facing.normalize();
        let mut best: Option<(Interact, f32)> = None;
        let mut consider = |it: Interact, pos: Vec3, prio: f32, best: &mut Option<(Interact, f32)>| {
            let d = (pos - crew.eye_pos()).length();
            let score = d + prio;
            if best.is_none_or(|(_, s)| score < s) {
                *best = Some((it, score));
            }
        };
        if crew.outside {
            for (i, node) in self.nodes.iter().enumerate() {
                if node.amount > 0 && (node.pos - crew.out_pos).length() < 3.2 {
                    consider(Interact::Node(i), node.pos, 0.0, &mut best);
                }
            }
            if crew.out_pos.distance(AIRLOCK_OUT) < 3.2 {
                consider(Interact::Airlock, AIRLOCK_OUT, 0.0, &mut best);
            }
            let _ = facing;
            return best.map(|(it, _)| it).unwrap_or(Interact::None);
        }
        let comp = crew.comp();
        for (i, b) in self.breaches.iter().enumerate() {
            if !b.patched && b.comp == comp {
                consider(Interact::Breach(i), b.pos, 0.0, &mut best);
            }
        }
        if self.compartments[comp].fire > 0.05 {
            consider(
                Interact::Fire(comp),
                Vec3::new(crew.x, 1.2, crew.z),
                0.4,
                &mut best,
            );
        }
        for (i, d) in self.devices.iter().enumerate() {
            if d.comp == comp {
                let pos = self.device_pos(i);
                if d.health < 0.97 {
                    consider(Interact::Device(i), pos, 0.3, &mut best);
                }
                consider(Interact::Station(d.kind), pos, 0.8, &mut best);
            }
        }
        for (i, c) in self.crew.iter().enumerate() {
            if i != crew_idx && c.alive && !c.outside && (c.hp < 85.0 || c.bleeding) {
                consider(Interact::Crew(i), c.body_pos(), 0.5, &mut best);
            }
        }
        for i in 0..5 {
            let xb = COMP_BOUNDS[i + 1];
            if (crew.x - xb).abs() < 1.6 && crew.z.abs() < 1.6 {
                consider(
                    Interact::Door(i),
                    Vec3::new(xb, 1.2, 0.0),
                    0.9,
                    &mut best,
                );
            }
        }
        if comp == 5 {
            consider(
                Interact::Airlock,
                Vec3::new(17.4, 1.4, 0.0),
                0.9,
                &mut best,
            );
        }
        let _ = facing;
        best.map(|(it, _)| it).unwrap_or(Interact::None)
    }

    pub(crate) fn apply_hold(&mut self, crew_idx: usize, it: Interact, dt: f32) {
        match it {
            Interact::Breach(bi) => self.patch_breach(crew_idx, bi, dt),
            Interact::Fire(comp) => self.extinguish(crew_idx, comp, dt),
            Interact::Device(di) => self.repair_device(crew_idx, di, dt),
            Interact::Crew(t) => self.treat(crew_idx, t, dt),
            Interact::Node(ni) => self.mine_node(crew_idx, ni, dt),
            _ => {}
        }
    }

    pub(crate) fn step(&mut self, dt: f32, input: Option<&InputFrame>) {
        if self.over {
            return;
        }
        self.time += dt;
        if self.bots_enabled {
            crate::bots::tick_crew(self, dt);
        }
        if !self.ai_all {
            if let Some(inp) = input {
                self.apply_player_input(inp, dt);
            }
        }
        self.power_step(dt);
        self.fluids_step(dt);
        self.fire_step(dt);
        self.motion_step(dt);
        self.crew_survival(dt);
        self.creatures_step(dt);
        self.craft_step(dt);
        self.mission_step(dt);
        self.director_step(dt);
        self.shake = (self.shake - dt * 1.5).max(0.0);
        self.muzzle = (self.muzzle - dt).max(0.0);
        self.sonar_timer = (self.sonar_timer - dt).max(0.0);
        if !self.any_alive() {
            self.over = true;
            self.events.push(SimEvent::Defeat);
        }
        if self.hull <= 0.0 {
            self.over = true;
            self.events.push(SimEvent::Defeat);
        }
    }

    fn apply_player_input(&mut self, inp: &InputFrame, dt: f32) {
        let idx = self.player_id;
        if inp.switch {
            self.switch_player();
            return;
        }
        let outside = self.crew[idx].outside;
        let speed = if outside {
            if inp.sprint { 5.0 } else { 3.2 }
        } else if inp.sprint {
            6.0
        } else {
            4.2
        };
        let move_dir = inp.move_dir;
        if move_dir.length() > 0.01 {
            if outside {
                let c = &mut self.crew[idx];
                c.out_pos += move_dir.normalize() * speed * dt;
                c.out_pos.x = c.out_pos.x.clamp(18.0, 60.0);
                c.out_pos.y = c.out_pos.y.clamp(-7.0, 7.0);
                c.out_pos.z = c.out_pos.z.clamp(-32.0, 32.0);
                c.yaw = move_dir.z.atan2(move_dir.x);
            } else {
                let comp = self.crew[idx].comp();
                let wading = if self.compartments[comp].water > 0.55 {
                    0.45
                } else if self.compartments[comp].water > 0.25 {
                    0.75
                } else {
                    1.0
                };
                let d = move_dir.normalize() * speed * wading * dt;
                self.move_inside(idx, d.x, d.z);
            }
        }
        match inp.hold {
            HoldAction::None => {}
            _ => {
                let it = self.nearest_interaction(idx, Vec3::new(1.0, 0.0, 0.0));
                let mapped = match (inp.hold, it) {
                    (HoldAction::Patch, Interact::Breach(b)) => Some(Interact::Breach(b)),
                    (HoldAction::Extinguish, Interact::Fire(c)) => Some(Interact::Fire(c)),
                    (HoldAction::Repair, Interact::Device(d)) => Some(Interact::Device(d)),
                    (HoldAction::Treat, Interact::Crew(t)) => Some(Interact::Crew(t)),
                    (HoldAction::Mine, Interact::Node(n)) => Some(Interact::Node(n)),
                    _ => None,
                };
                if let Some(it) = mapped {
                    self.apply_hold(idx, it, dt);
                }
            }
        }
        if inp.fire {
            // Fire origin/dir are set by the caller through the view helpers
            // in main; here we only consume ammo via player_fire_args.
            let (origin, dir) = self.player_view_ray(idx);
            self.player_fire(origin, dir);
        }
    }

    /// Camera ray for the possessed crew member (presentation helper).
    pub(crate) fn player_view_ray(&self, idx: usize) -> (Vec3, Vec3) {
        let c = &self.crew[idx];
        let dir = Vec3::new(c.yaw.cos(), 0.0, c.yaw.sin());
        (c.eye_pos(), dir)
    }

    fn power_step(&mut self, dt: f32) {
        let reactor_h = self.device_health(DeviceKind::Reactor);
        let engine_h = self.device_health(DeviceKind::Engine);
        let o2gen_h = self.device_health(DeviceKind::OxygenGen);
        let turret_h = self.device_health(DeviceKind::Turret);
        // Reactor auto-throttle tracks estimated demand.
        if self.reactor_auto {
            let demand_est = 12.0
                + self.helm_throttle.abs() * 38.0 * engine_h
                + if self.devices[self.device(DeviceKind::OxygenGen)].on {
                    16.0 * o2gen_h
                } else {
                    0.0
                }
                + self.compartments.iter().filter(|c| c.pump_on).count() as f32 * 3.0
                + if self.craft.is_some() { 14.0 } else { 0.0 }
                + if self.turret_manned() { 8.0 } else { 0.0 };
            let target = (demand_est / 135.0).clamp(0.22, 0.95);
            self.reactor_throttle += (target - self.reactor_throttle) * (dt * 0.8).min(1.0);
        }
        if self.rod_charge > 0.0 {
            self.rod_charge = (self.rod_charge - self.reactor_throttle * dt * 0.004).max(0.0);
        }
        let fuel_ok = self.rod_charge > 0.005;
        self.reactor_heat += ((self.reactor_throttle * 0.9) - self.reactor_heat) * (dt * 0.25).min(1.0);
        if self.reactor_heat > 0.92 && hash01(self.time * 3.1) < dt * 0.02 {
            self.compartments[0].fire = self.compartments[0].fire.max(0.4);
            self.events.push(SimEvent::Fire(0));
        }
        let generated = if fuel_ok {
            self.reactor_throttle * 135.0 * reactor_h
        } else {
            0.0
        };
        let demand = 12.0
            + self.helm_throttle.abs() * 38.0 * engine_h
            + if self.devices[self.device(DeviceKind::OxygenGen)].on {
                16.0 * o2gen_h
            } else {
                0.0
            }
            + self.compartments.iter().filter(|c| c.pump_on).count() as f32 * 3.0
            + if self.craft.is_some() { 14.0 } else { 0.0 }
            + if self.turret_manned() { 8.0 * turret_h } else { 0.0 }
            + if self.sonar_timer > 0.0 { 18.0 } else { 0.0 };
        let demand = demand.max(1.0);
        let target_brownout = if generated >= demand {
            self.battery_charge = (self.battery_charge + (generated - demand) * dt * 0.05).min(100.0);
            1.0
        } else {
            let deficit = demand - generated;
            let discharge = (self.battery_charge * 2.0).min(deficit);
            self.battery_charge = (self.battery_charge - discharge * dt * 0.35).max(0.0);
            ((generated + discharge) / demand).clamp(0.0, 1.0)
        };
        self.brownout += (target_brownout - self.brownout) * (dt * 3.0).min(1.0);
    }

    fn fluids_step(&mut self, dt: f32) {
        let pump_h = self.device_health(DeviceKind::Pump);
        let o2gen_h = self.device_health(DeviceKind::OxygenGen);
        let depth_factor = 0.6 + self.depth / 200.0;
        // Breach inflow + pump outflow.
        let mut inflow = [0.0f32; COMP_COUNT];
        for b in &self.breaches {
            if !b.patched {
                inflow[b.comp] += b.severity * 0.11 * depth_factor;
            }
        }
        for comp in 0..COMP_COUNT {
            let c = &mut self.compartments[comp];
            c.water += inflow[comp] * dt;
            if c.pump_on {
                c.water -= 0.045 * self.brownout * (0.3 + 0.7 * pump_h) * dt;
            }
            c.water = c.water.clamp(0.0, 1.0);
            c.oxygen = (c.oxygen - inflow[comp] * 1.5 * dt).clamp(0.0, 1.0);
        }
        // Door flow equalizes water and oxygen.
        for i in 0..5 {
            if !self.doors[i] {
                continue;
            }
            let (a, b) = (self.compartments[i].water, self.compartments[i + 1].water);
            let tr = (a - b) * 0.35 * dt;
            self.compartments[i].water = (a - tr).clamp(0.0, 1.0);
            self.compartments[i + 1].water = (b + tr).clamp(0.0, 1.0);
            let (oa, ob) = (
                self.compartments[i].oxygen,
                self.compartments[i + 1].oxygen,
            );
            let tro = (oa - ob) * 0.5 * dt;
            self.compartments[i].oxygen = (oa - tro).clamp(0.0, 1.0);
            self.compartments[i + 1].oxygen = (ob + tro).clamp(0.0, 1.0);
        }
        // Oxygen generation in the engineering compartment.
        let o2_idx = self.device(DeviceKind::OxygenGen);
        if self.devices[o2_idx].on {
            let c = &mut self.compartments[1];
            c.oxygen = (c.oxygen + 0.05 * self.brownout * o2gen_h * dt).min(1.0);
        }
        // Crew consumption.
        for crew in &self.crew {
            if crew.alive && !crew.outside {
                let c = &mut self.compartments[crew.comp()];
                c.oxygen = (c.oxygen - 0.004 * dt).clamp(0.0, 1.0);
            }
        }
    }

    fn fire_step(&mut self, dt: f32) {
        for comp in 0..COMP_COUNT {
            let c = &mut self.compartments[comp];
            if c.fire <= 0.0 {
                // Ignition from damaged powered devices.
                let damaged = self.devices.iter().any(|d| d.comp == comp && d.health < 0.35);
                let rate = if comp == 0 && self.reactor_heat > 0.9 {
                    0.05
                } else if damaged {
                    0.004
                } else {
                    0.0
                };
                if rate > 0.0 && hash01(self.time * 7.0 + comp as f32 * 31.0) < rate * dt {
                    c.fire = 0.3;
                    c.burned_breach_done = false;
                    self.events.push(SimEvent::Fire(comp));
                }
                continue;
            }
            let damp = (1.0 - (c.water - 0.45).max(0.0) * 2.0).clamp(0.1, 1.0);
            c.fire = (c.fire + 0.04 * damp * dt).min(1.0);
            c.oxygen = (c.oxygen - 0.01 * dt).clamp(0.0, 1.0);
            if c.fire > 0.8 && !c.burned_breach_done {
                c.burned_breach_done = true;
                self.add_breach(comp, 0.4);
            }
        }
        for d in &mut self.devices {
            let f = self.compartments[d.comp].fire;
            if f > 0.0 {
                d.health = (d.health - f * 0.025 * dt).max(0.0);
            }
            let w = self.compartments[d.comp].water;
            if w > 0.75
                && matches!(
                    d.kind,
                    DeviceKind::Reactor
                        | DeviceKind::Battery
                        | DeviceKind::OxygenGen
                        | DeviceKind::Turret
                        | DeviceKind::Helm
                )
            {
                d.health = (d.health - 0.01 * dt).max(0.0);
            }
        }
    }

    fn motion_step(&mut self, dt: f32) {
        let engine_h = self.device_health(DeviceKind::Engine);
        let captain_at_helm = self.crew.iter().enumerate().any(|(i, c)| {
            c.alive
                && !c.outside
                && c.comp() == 4
                && (c.role == Role::Captain || i == self.player_id)
        });
        let eff_throttle = if captain_at_helm {
            self.helm_throttle
        } else {
            0.0
        };
        self.speed = eff_throttle * 9.0 * self.brownout * engine_h;
        let sink = self.total_water() * 3.0;
        let lift = if captain_at_helm {
            self.ballast_trim * 2.5 * self.brownout
        } else {
            0.0
        };
        self.depth = (self.depth + (sink - lift) * dt).clamp(5.0, 300.0);
        if self.depth > CRUSH_DEPTH {
            let over = (self.depth - CRUSH_DEPTH) / 10.0;
            self.hull = (self.hull - over * 0.01 * dt).max(0.0);
            self.shake = self.shake.max(0.4);
        }
    }

    fn crew_survival(&mut self, dt: f32) {
        let mut deaths = Vec::new();
        for (i, crew) in self.crew.iter_mut().enumerate() {
            if !crew.alive {
                continue;
            }
            let (o2_eff, in_fire, deep) = if crew.outside {
                let depth_eff = (45.0f32).max(0.0); // placeholder replaced below
                let _ = depth_eff;
                (if crew.tank > 0.0 { 1.0 } else { 0.0 }, false, false)
            } else {
                let comp = crew.comp();
                let c = &self.compartments[comp];
                let head_under = c.water * COMP_HEIGHT > 1.55;
                (
                    if head_under { 0.0 } else { c.oxygen },
                    c.fire > 0.25,
                    false,
                )
            };
            if crew.outside {
                crew.tank = (crew.tank - dt).max(0.0);
            }
            let _ = deep;
            if o2_eff < 0.25 {
                crew.o2_meter -= dt * 4.0;
            } else {
                crew.o2_meter = (crew.o2_meter + dt * 3.0).min(100.0);
            }
            let mut drain = 0.0;
            if crew.o2_meter < 50.0 {
                drain += 2.0;
            }
            if crew.o2_meter <= 0.0 {
                drain += 6.0;
            }
            if crew.bleeding {
                drain += 1.2;
            }
            if in_fire {
                drain += 4.0;
            }
            if !crew.outside && self.depth > CRUSH_DEPTH {
                drain += 2.0;
            }
            if crew.outside {
                let depth_eff = self.depth - crew.out_pos.y;
                if depth_eff > 260.0 {
                    drain += 3.0;
                }
            }
            crew.hp -= drain * dt;
            if crew.hp <= 0.0 {
                crew.hp = 0.0;
                crew.alive = false;
                deaths.push(i);
            }
        }
        for i in deaths {
            self.events.push(SimEvent::Death(i));
        }
        if !self.crew[self.player_id].alive {
            self.switch_player();
        }
    }

    fn creatures_step(&mut self, dt: f32) {
        let mut dead: Vec<usize> = Vec::new();
        for idx in 0..self.creatures.len() {
            let (kind, pos, seed) = {
                let c = &self.creatures[idx];
                (c.kind, c.pos, c.seed)
            };
            match kind {
                CreatureKind::Crawler => {
                    // Hunt nearest inside crew member.
                    let target = self
                        .crew
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| c.alive && !c.outside)
                        .min_by_key(|(_, c)| {
                            ((c.x - pos.x).powi(2) + (c.z - pos.z).powi(2)) as i32
                        })
                        .map(|(i, _)| i);
                    if let Some(ti) = target {
                        let tp = self.crew[ti].body_pos();
                        let to = Vec3::new(tp.x - pos.x, 0.0, tp.z - pos.z);
                        let dist = to.length();
                        let c = &mut self.creatures[idx];
                        if dist > 1.1 {
                            let dir = to.normalize();
                            c.pos += dir * 2.6 * dt;
                            c.pos.y = 0.45;
                        } else {
                            c.cooldown -= dt;
                            if c.cooldown <= 0.0 {
                                c.cooldown = 0.9;
                                let dmg = 6.0 + hash01(self.time * 7.0 + seed) * 5.0;
                                let crew = &mut self.crew[ti];
                                crew.hp -= dmg;
                                if hash01(self.time * 3.0 + seed * 2.0) < 0.25 {
                                    crew.bleeding = true;
                                }
                                if crew.hp <= 0.0 {
                                    crew.hp = 0.0;
                                    crew.alive = false;
                                    self.events.push(SimEvent::Death(ti));
                                }
                            }
                        }
                    }
                }
                CreatureKind::Spitter => {
                    let anchor = Vec3::new(
                        36.0 + (self.time * 0.3 + seed).cos() * 7.0,
                        1.0 + (self.time * 0.5 + seed).sin() * 2.0,
                        (self.time * 0.22 + seed).sin() * 10.0,
                    );
                    let c = &mut self.creatures[idx];
                    let to = anchor - c.pos;
                    if to.length() > 0.5 {
                        c.pos += to.normalize() * 2.2 * dt;
                    }
                    c.cooldown -= dt;
                    if c.cooldown <= 0.0 {
                        c.cooldown = 3.5;
                        if let Some(ti) = self
                            .crew
                            .iter()
                            .position(|cr| cr.alive && cr.outside)
                        {
                            let crew = &mut self.crew[ti];
                            crew.hp -= 8.0;
                            crew.bleeding = true;
                            if crew.hp <= 0.0 {
                                crew.hp = 0.0;
                                crew.alive = false;
                                self.events.push(SimEvent::Death(ti));
                            }
                        } else {
                            self.hull = (self.hull - 0.004).max(0.0);
                        }
                    }
                }
                CreatureKind::Raptor => {
                    let target = Vec3::new(18.0, 1.5, 0.0);
                    let dist = (target - self.creatures[idx].pos).length();
                    let comp = (hash01(self.time) * 5.0) as usize;
                    if dist < 3.0 {
                        // Ram: breach + shake, raptor flees and despawns.
                        self.creatures[idx].hp = 0.0;
                        self.shake = 1.0;
                        self.hull = (self.hull - 0.08).max(0.0);
                        self.events.push(SimEvent::Ram);
                        self.add_breach(comp.min(5), 0.65);
                    } else {
                        let dir = (target - self.creatures[idx].pos).normalize();
                        self.creatures[idx].pos += dir * 7.0 * dt;
                    }
                }
            }
            if self.creatures[idx].hp <= 0.0 {
                dead.push(idx);
            }
        }
        // Turret fire (manned + powered + ammo).
        if self.turret_manned() && self.stores.ammo > 0 {
            let turret_h = self.device_health(DeviceKind::Turret);
            let target = self
                .creatures
                .iter()
                .position(|c| c.hp > 0.0 && c.pos.x > 18.0 && (c.pos - Vec3::new(18.0, 1.5, 0.0)).length() < 58.0);
            if let Some(ti) = target {
                self.damage_creature(ti, 16.0 * self.brownout * turret_h * dt);
                self.ammo_acc += dt * 6.0;
                while self.ammo_acc >= 1.0 && self.stores.ammo > 0 {
                    self.ammo_acc -= 1.0;
                    self.stores.ammo -= 1;
                }
            }
        }
        if !dead.is_empty() {
            let dead_set: std::collections::HashSet<usize> = dead.into_iter().collect();
            let mut i = 0usize;
            self.creatures.retain(|_| {
                let keep = !dead_set.contains(&i);
                i += 1;
                keep
            });
        }
    }

    fn craft_step(&mut self, dt: f32) {
        let Some((recipe, remaining, crafter)) = self.craft else {
            return;
        };
        let fab_h = self.device_health(DeviceKind::Fabricator);
        if self.brownout < 0.3 || fab_h < 0.2 {
            return;
        }
        let skill = self.crew.get(crafter).map(|c| c.skill).unwrap_or(0.3);
        let remaining = remaining - dt * (0.6 + 0.8 * skill) * fab_h;
        if remaining <= 0.0 {
            self.craft = None;
            self.apply_craft_output(recipe);
        } else {
            self.craft = Some((recipe, remaining, crafter));
        }
    }

    fn mission_step(&mut self, dt: f32) {
        match self.mission.leg {
            Leg::Prep => {
                if self.speed > 1.0 {
                    self.mission.leg = Leg::CargoRun;
                    self.mission.route_remaining = 900.0;
                    self.events.push(SimEvent::MissionAdvance(Leg::CargoRun));
                }
            }
            Leg::CargoRun | Leg::FinalRun => {
                self.mission.route_remaining -= self.speed * dt;
                if self.mission.route_remaining <= 0.0 {
                    if self.mission.leg == Leg::CargoRun {
                        let payout = if self.stores.cargo > 0 {
                            150 + (self.hull * 50.0) as u32
                        } else {
                            40
                        };
                        self.run_marks += payout;
                        self.stores.cargo = 0;
                        self.mission.leg = Leg::Mining;
                        self.events.push(SimEvent::MissionAdvance(Leg::Mining));
                    } else {
                        self.mission.leg = Leg::Done;
                        self.run_marks += 300;
                        self.won = true;
                        self.over = true;
                        self.events.push(SimEvent::Victory);
                    }
                }
            }
            Leg::Mining => {
                if self.mission.samples >= 3 {
                    self.mission.leg = Leg::Nest;
                    self.events.push(SimEvent::MissionAdvance(Leg::Nest));
                    self.spawn_spitters(3);
                }
            }
            Leg::Nest => {
                if self.mission.nest_killed >= 3 {
                    self.mission.leg = Leg::FinalRun;
                    self.mission.route_remaining = 1200.0;
                    self.ev_ram2 = false;
                    self.ev_board2 = false;
                    self.events.push(SimEvent::MissionAdvance(Leg::FinalRun));
                }
            }
            Leg::Done => {}
        }
    }

    fn spawn_spitters(&mut self, n: usize) {
        for i in 0..n {
            self.creatures.push(Creature {
                kind: CreatureKind::Spitter,
                pos: Vec3::new(38.0 + i as f32 * 4.0, 1.0 + i as f32, -8.0 + i as f32 * 8.0),
                hp: CreatureKind::Spitter.max_hp(),
                cooldown: 2.0 + i as f32,
                seed: i as f32 * 3.7 + 1.0,
            });
        }
    }

    fn director_step(&mut self, dt: f32) {
        self.director_t -= dt;
        match self.mission.leg {
            Leg::CargoRun => {
                if !self.ev_ram && self.mission.route_remaining < 650.0 {
                    self.ev_ram = true;
                    self.creatures.push(Creature {
                        kind: CreatureKind::Raptor,
                        pos: Vec3::new(58.0, 2.0, 6.0),
                        hp: CreatureKind::Raptor.max_hp(),
                        cooldown: 0.0,
                        seed: 4.2,
                    });
                }
                if !self.ev_board && self.mission.route_remaining < 320.0 {
                    self.ev_board = true;
                    for (k, comp) in [2usize, 5].iter().enumerate() {
                        self.creatures.push(Creature {
                            kind: CreatureKind::Crawler,
                            pos: Vec3::new(comp_center(*comp), 0.45, 1.5 - k as f32 * 3.0),
                            hp: CreatureKind::Crawler.max_hp(),
                            cooldown: 0.5,
                            seed: 9.1 + k as f32 * 2.3,
                        });
                    }
                }
            }
            Leg::FinalRun => {
                if !self.ev_ram2 && self.mission.route_remaining < 700.0 {
                    self.ev_ram2 = true;
                    self.creatures.push(Creature {
                        kind: CreatureKind::Raptor,
                        pos: Vec3::new(58.0, -1.0, -8.0),
                        hp: CreatureKind::Raptor.max_hp(),
                        cooldown: 0.0,
                        seed: 7.7,
                    });
                }
                if !self.ev_board2 && self.mission.route_remaining < 400.0 {
                    self.ev_board2 = true;
                    for k in 0..2 {
                        self.creatures.push(Creature {
                            kind: CreatureKind::Crawler,
                            pos: Vec3::new(comp_center(1 + k * 3), 0.45, -1.5 + k as f32 * 3.0),
                            hp: CreatureKind::Crawler.max_hp(),
                            cooldown: 0.5,
                            seed: 12.0 + k as f32,
                        });
                    }
                }
            }
            Leg::Mining => {
                if self.director_t <= 0.0 {
                    self.director_t = 25.0;
                    if self.crew.iter().any(|c| c.alive && c.outside) {
                        self.spawn_spitters(1);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn take_events(&mut self) -> Vec<SimEvent> {
        std::mem::take(&mut self.events)
    }
}

impl Creature {
    fn loot_minerals_copy(&self) -> u32 {
        self.kind.loot_minerals()
    }
}
