//! Crew bot brain: priority tasks (treat -> fire -> breach -> repair -> heal
//! -> role post), door-aware movement along the corridor, EVA mining runs.
//! The possessed player character is skipped unless `ai_all` (selftest).

use crate::sim::*;

pub(crate) fn tick_crew(sim: &mut Sim, dt: f32) {
    helm_ai(sim, dt);
    for i in 0..sim.crew.len() {
        if !sim.crew[i].alive {
            continue;
        }
        if i == sim.player_id && !sim.ai_all {
            continue;
        }
        // Armed crew engage boarders in their compartment.
        if !sim.crew[i].outside {
            crew_combat(sim, i, dt);
        }
        think(sim, i, dt);
    }
}

fn helm_ai(sim: &mut Sim, dt: f32) {
    let target_throttle = match sim.mission.leg {
        Leg::Prep => 0.8,
        Leg::CargoRun | Leg::FinalRun => 0.85,
        Leg::Mining | Leg::Nest | Leg::Done => 0.0,
    };
    sim.helm_throttle += (target_throttle - sim.helm_throttle) * (dt * 0.7).min(1.0);
    let target_depth = match sim.mission.leg {
        Leg::CargoRun => 60.0,
        Leg::Mining | Leg::Nest => 85.0,
        Leg::FinalRun => 150.0,
        _ => 45.0,
    };
    sim.ballast_trim = ((sim.depth - target_depth) / 50.0).clamp(-1.0, 1.0);
}

fn crew_combat(sim: &mut Sim, i: usize, dt: f32) {
    if sim.stores.ammo == 0 {
        return;
    }
    let (comp, skill, role) = {
        let c = &sim.crew[i];
        (c.comp(), c.skill, c.role)
    };
    let dps = if role == Role::Security { 9.0 } else { 4.0 };
    let target = sim
        .creatures
        .iter()
        .position(|c| c.kind == CreatureKind::Crawler && comp_at(c.pos.x) == comp);
    if let Some(ti) = target {
        sim.damage_creature(ti, dps * dt * (0.6 + skill));
        sim.ammo_acc += dt * 5.0;
        while sim.ammo_acc >= 1.0 && sim.stores.ammo > 0 {
            sim.ammo_acc -= 1.0;
            sim.stores.ammo -= 1;
        }
    }
}

fn home_comp(role: Role) -> usize {
    match role {
        Role::Captain => 4,
        Role::Engineer => 0,
        Role::Mechanic => 2,
        Role::Medic => 3,
        Role::Security => 5,
    }
}

fn choose_task(sim: &Sim, i: usize) -> Task {
    let crew = &sim.crew[i];
    // EVA continuity: a miner outside keeps mining (or heads back low on air).
    if crew.outside {
        if crew.tank < 18.0 || sim.mission.leg != Leg::Mining {
            return Task::ReturnInside;
        }
        return Task::Mine;
    }
    if crew.bleeding || crew.hp < 45.0 {
        return Task::Treat(i);
    }
    if crew.role == Role::Security {
        if let Some(c) = sim
            .creatures
            .iter()
            .find(|c| c.kind == CreatureKind::Crawler)
        {
            return Task::GoTo(c.pos.x);
        }
    }
    // Nest clearing is a turret fight: security stays on the scope.
    if crew.role == Role::Security && sim.mission.leg == Leg::Nest {
        return Task::ManTurret;
    }
    // Fire first: nearest burning compartment.
    let mut best_fire: Option<(usize, f32)> = None;
    for comp in 0..COMP_COUNT {
        let f = sim.compartments[comp].fire;
        if f > 0.15 {
            let d = (comp_center(comp) - crew.x).abs();
            if best_fire.is_none_or(|(_, bd)| d < bd) {
                best_fire = Some((comp, d));
            }
        }
    }
    if let Some((comp, _)) = best_fire {
        return Task::Extinguish(comp);
    }
    // Unpatched breaches: mechanic preferred, anyone nearby can patch.
    let mut best_breach: Option<(usize, f32)> = None;
    for (bi, b) in sim.breaches.iter().enumerate() {
        if b.patched {
            continue;
        }
        let d = (comp_center(b.comp) - crew.x).abs();
        let score = if crew.role == Role::Mechanic {
            d * 0.5
        } else {
            d
        };
        if best_breach.is_none_or(|(_, bs)| score < bs) {
            best_breach = Some((bi, score));
        }
    }
    if let Some((bi, _)) = best_breach {
        // Only one patcher per breach: the first crew in iteration order
        // claims it; others skip to repair work.
        let claimed = sim
            .crew
            .iter()
            .enumerate()
            .any(|(j, c)| j != i && c.alive && c.task == Task::Patch(bi));
        if !claimed {
            return Task::Patch(bi);
        }
    }
    // Critical device damage.
    let mut best_dev: Option<(usize, f32)> = None;
    for (di, d) in sim.devices.iter().enumerate() {
        if d.health < 0.45 {
            let dist = (comp_center(d.comp) - crew.x).abs();
            let score = match crew.role {
                Role::Engineer => dist * 0.6,
                Role::Mechanic => dist * 0.8,
                _ => dist,
            };
            if best_dev.is_none_or(|(_, bs)| score < bs) {
                best_dev = Some((di, score));
            }
        }
    }
    if let Some((di, _)) = best_dev {
        return Task::Repair(di);
    }
    // Medic work: treat the most injured other crew member.
    if crew.role == Role::Medic || !sim.crew.iter().any(|c| c.alive && c.role == Role::Medic) {
        let mut worst: Option<(usize, f32)> = None;
        for (j, c) in sim.crew.iter().enumerate() {
            if j != i && c.alive && (c.hp < 70.0 || c.bleeding) {
                if worst.is_none_or(|(_, bh)| c.hp < bh) {
                    worst = Some((j, c.hp));
                }
            }
        }
        if let Some((j, _)) = worst {
            return Task::Treat(j);
        }
    }
    // EVA mining during the Mining leg: one miner at a time, not the captain.
    if sim.mission.leg == Leg::Mining && sim.mission.samples < 3 && crew.role != Role::Captain {
        let someone_out = sim.crew.iter().any(|c| c.alive && c.outside);
        let someone_mining = sim
            .crew
            .iter()
            .enumerate()
            .any(|(j, c)| j != i && c.alive && c.task == Task::Mine);
        if !someone_out && !someone_mining {
            return Task::Mine;
        }
    }
    // Role post.
    match crew.role {
        Role::Security => Task::ManTurret,
        role => Task::Work(home_comp(role)),
    }
}

/// Move inside along the corridor toward `target_x`, opening doors unless
/// the divider is sealed by a large water differential. Returns arrival.
fn move_toward_x(sim: &mut Sim, i: usize, target_x: f32, dt: f32) -> bool {
    let (ox, oz, skill, outside) = {
        let c = &sim.crew[i];
        (c.x, c.z, c.skill, c.outside)
    };
    if outside {
        return false;
    }
    let dx = target_x - ox;
    if dx.abs() < 0.4 {
        return true;
    }
    let comp = comp_at(ox);
    let wading = if sim.compartments[comp].water > 0.55 {
        0.45
    } else if sim.compartments[comp].water > 0.25 {
        0.75
    } else {
        1.0
    };
    let speed = 2.3 * wading * (0.75 + 0.35 * skill);
    let step = dx.signum() * dx.abs().min(speed * dt);
    let from = comp_at(ox);
    let to = comp_at(ox + step);
    if from != to {
        let div = from.min(to);
        if !sim.doors[div] {
            let diff = (sim.compartments[from].water - sim.compartments[to].water).abs();
            if diff > 0.55 {
                return false; // sealed by floodwater: do not open
            }
            sim.doors[div] = true;
        }
    }
    let dz = -oz * (dt * 2.5).min(1.0);
    sim.move_inside(i, step, dz);
    (sim.crew[i].x - target_x).abs() < 0.45
}

fn move_outside_toward(sim: &mut Sim, i: usize, target: redox_math::Vec3, dt: f32) -> bool {
    let c = &mut sim.crew[i];
    let to = target - c.out_pos;
    let dist = to.length();
    if dist < 2.2 {
        c.yaw = to.z.atan2(to.x);
        return true;
    }
    let dir = to.normalize();
    c.out_pos += dir * 3.2 * dt;
    c.out_pos.x = c.out_pos.x.clamp(18.0, 60.0);
    c.out_pos.y = c.out_pos.y.clamp(-7.0, 7.0);
    c.out_pos.z = c.out_pos.z.clamp(-32.0, 32.0);
    c.yaw = dir.z.atan2(dir.x);
    false
}

fn think(sim: &mut Sim, i: usize, dt: f32) {
    let task = choose_task(sim, i);
    sim.crew[i].task = task;
    match task {
        Task::Idle => {}
        Task::GoTo(x) => {
            move_toward_x(sim, i, x, dt);
        }
        Task::Patch(bi) => {
            let Some(b) = sim.breaches.get(bi).cloned() else {
                return;
            };
            if b.patched {
                sim.crew[i].task = Task::Idle;
                return;
            }
            if move_toward_x(sim, i, b.pos.x, dt) {
                sim.patch_breach(i, bi, dt);
            }
        }
        Task::Repair(di) => {
            let target_x = comp_center(sim.devices[di].comp);
            if move_toward_x(sim, i, target_x, dt) {
                sim.repair_device(i, di, dt);
            }
        }
        Task::Extinguish(comp) => {
            if move_toward_x(sim, i, comp_center(comp), dt) {
                sim.extinguish(i, comp, dt);
            }
        }
        Task::Treat(t) => {
            if t == i {
                sim.treat(i, i, dt);
            } else if !sim.crew[t].outside {
                let tx = sim.crew[t].x;
                if move_toward_x(sim, i, tx, dt) {
                    sim.treat(i, t, dt);
                }
            }
        }
        Task::Work(comp) => {
            if move_toward_x(sim, i, comp_center(comp), dt) {
                work_at_post(sim, i, comp, dt);
            }
        }
        Task::ManTurret => {
            move_toward_x(sim, i, comp_center(5), dt);
        }
        Task::Mine => mine_execute(sim, i, dt),
        Task::ReturnInside => return_execute(sim, i, dt),
    }
}

fn work_at_post(sim: &mut Sim, i: usize, comp: usize, _dt: f32) {
    match comp {
        0 => {
            // Engineer: keep the reactor fed and on auto.
            sim.reactor_auto = true;
            if sim.rod_charge < 0.05 {
                sim.install_rod(i);
            }
        }
        2 => {
            // Mechanic at the fabricator: keep ammo/bandages topped up.
            if sim.craft.is_none() {
                if sim.stores.ammo < 40 {
                    sim.start_craft(i, 2);
                } else if sim.stores.bandages < 3 {
                    sim.start_craft(i, 1);
                }
            }
        }
        3 => {
            // Medic idle duty: treat anyone hurt in the medbay.
            let injured = sim
                .crew
                .iter()
                .position(|c| c.alive && !c.outside && c.comp() == 3 && (c.hp < 90.0 || c.bleeding));
            if let Some(t) = injured {
                if t != i {
                    sim.treat(i, t, _dt);
                }
            }
        }
        _ => {}
    }
}

fn mine_execute(sim: &mut Sim, i: usize, dt: f32) {
    if !sim.crew[i].outside {
        if move_toward_x(sim, i, comp_center(5), dt) {
            sim.toggle_airlock(i);
        }
        return;
    }
    if sim.mission.samples >= 3 || sim.crew[i].tank < 18.0 {
        return_execute(sim, i, dt);
        return;
    }
    let target = sim
        .nodes
        .iter()
        .position(|n| n.amount > 0)
        .map(|ni| (ni, sim.nodes[ni].pos));
    let Some((ni, pos)) = target else {
        return_execute(sim, i, dt);
        return;
    };
    if move_outside_toward(sim, i, pos, dt) {
        sim.mine_node(i, ni, dt);
    }
}

fn return_execute(sim: &mut Sim, i: usize, dt: f32) {
    if sim.crew[i].outside {
        if move_outside_toward(sim, i, AIRLOCK_OUT, dt) {
            sim.toggle_airlock(i);
        }
    } else {
        move_toward_x(sim, i, comp_center(5), dt);
    }
}
