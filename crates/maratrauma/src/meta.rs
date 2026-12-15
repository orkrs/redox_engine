//! Persistent meta profile (marks bank), headless selftest driver and unit tests.

use crate::sim::Sim;

/// Persistent meta profile (marks bank across runs), temp-dir text file.
#[derive(Clone, Debug, Default)]
pub(crate) struct MetaProfile {
    pub(crate) marks: u32,
    pub(crate) best_dist: u32,
    pub(crate) runs: u32,
    pub(crate) wins: u32,
    pub(crate) kills: u32,
}

pub(crate) fn meta_path() -> std::path::PathBuf {
    std::env::temp_dir().join("redox_maratrama_profile.txt")
}

pub(crate) fn load_meta() -> MetaProfile {
    let mut meta = MetaProfile::default();
    if let Ok(text) = std::fs::read_to_string(meta_path()) {
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let Ok(n) = v.trim().parse::<u32>() else {
                continue;
            };
            match k {
                "marks" => meta.marks = n,
                "best_dist" => meta.best_dist = n,
                "runs" => meta.runs = n,
                "wins" => meta.wins = n,
                "kills" => meta.kills = n,
                _ => {}
            }
        }
    }
    meta
}

pub(crate) fn save_meta(meta: &MetaProfile) {
    let _ = std::fs::write(
        meta_path(),
        format!(
            "marks={}\nbest_dist={}\nruns={}\nwins={}\nkills={}\n",
            meta.marks, meta.best_dist, meta.runs, meta.wins, meta.kills
        ),
    );
}

impl MetaProfile {
    pub(crate) fn apply_run(&mut self, sim: &Sim) {
        self.marks += sim.run_marks;
        self.kills += sim.kills;
        self.runs += 1;
        if sim.won {
            self.wins += 1;
        }
        let d = (sim.time * sim.speed.max(1.0)) as u32;
        if d > self.best_dist {
            self.best_dist = d;
        }
    }
}

/// Headless survival check: the bot crew (captain included) must run the
/// whole route — cargo delivery, EVA mining, nest clearing, final leg.
pub(crate) fn selftest() -> bool {
    let mut sim = Sim::new();
    sim.ai_all = true;
    let dt = 0.1;
    for step in 0..12000 {
        sim.step(dt, None);
        if step % 1000 == 0 {
            eprintln!(
                "t={:.0} leg={:?} alive={} hull={:.2} depth={:.0} water_max={:.2} breaches={} fires={} route={:.0}",
                sim.time,
                sim.mission.leg,
                sim.crew.iter().filter(|c| c.alive).count(),
                sim.hull,
                sim.depth,
                sim.compartments.iter().map(|c| c.water).fold(0.0f32, f32::max),
                sim.breaches.iter().filter(|b| !b.patched).count(),
                sim.compartments.iter().filter(|c| c.fire > 0.05).count(),
                sim.mission.route_remaining,
            );
        }
        if sim.over {
            break;
        }
    }
    let ok = sim.won
        && sim.mission.samples >= 3
        && sim.kills >= 3
        && sim.crew.iter().filter(|c| c.alive).count() >= 2;
    println!(
        "selftest: leg={:?} samples={} kills={} hull={:.2} depth={:.0} alive={} marks={} won={} -> {}",
        sim.mission.leg,
        sim.mission.samples,
        sim.kills,
        sim.hull,
        sim.depth,
        sim.crew.iter().filter(|c| c.alive).count(),
        sim.run_marks,
        sim.won,
        if ok { "PASS" } else { "FAIL" }
    );
    ok
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use crate::sim::*;

    #[test]
    fn patching_breach_stops_inflow() {
        let mut sim = Sim::new();
        sim.bots_enabled = false;
        sim.add_breach(2, 0.8);
        for _ in 0..50 {
            sim.step(0.1, None);
        }
        let flooded = sim.compartments[2].water;
        assert!(flooded > 0.02, "unpatched breach should flood, water={flooded}");
        sim.breaches[0].patched = true;
        for _ in 0..100 {
            sim.step(0.1, None);
        }
        assert!(
            sim.compartments[2].water < flooded,
            "pumps should drain after patching"
        );
    }

    #[test]
    fn reactor_without_rod_goes_dark() {
        let mut sim = Sim::new();
        sim.bots_enabled = false;
        sim.rod_charge = 0.0;
        sim.battery_charge = 0.0;
        for _ in 0..30 {
            sim.step(0.1, None);
        }
        assert!(sim.brownout < 0.9, "no rod -> brownout, got {}", sim.brownout);
    }

    #[test]
    fn crafting_consumes_and_produces() {
        let mut sim = Sim::new();
        sim.crew[2].x = -3.0; // mechanic in cargo
        let scrap_before = sim.stores.scrap;
        assert!(sim.start_craft(2, 0));
        assert_eq!(sim.stores.scrap, scrap_before - 2);
        let tanks_before = sim.stores.o2_tanks;
        for _ in 0..200 {
            sim.step(0.1, None);
            if sim.craft.is_none() {
                break;
            }
        }
        assert_eq!(sim.stores.o2_tanks, tanks_before + 1);
    }
}
