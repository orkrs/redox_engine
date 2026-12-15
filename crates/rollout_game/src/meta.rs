//! Meta progression: banked coins, shop purchases/equips, upgrades and
//! lifetime goals. Persisted as `key=value` lines in the temp dir next to
//! the best-distance file. Cosmetic items (skins/trails) never touch the
//! deterministic Sim; upgrades feed it through `SimConfig`.

use crate::sim::{SimConfig, START_SPEED};

pub(crate) const SKIN_PRICES: [u32; 4] = [0, 100, 250, 600];
pub(crate) const TRAIL_PRICES: [u32; 3] = [0, 150, 400];
pub(crate) const UPGRADE_MAX: [u8; 4] = [3, 3, 3, 2];
/// Cost of buying the next level: `UPGRADE_COSTS[upgrade][current_level]`.
pub(crate) const UPGRADE_COSTS: [[u32; 3]; 4] = [
    [50, 120, 300],
    [60, 150, 350],
    [50, 120, 300],
    [100, 250, 0],
];

/// Lifetime goals: (threshold, bank reward) per tier.
pub(crate) const GOAL_COINS: [(u32, u32); 3] = [(100, 50), (500, 150), (2500, 400)];
pub(crate) const GOAL_NEAR: [(u32, u32); 3] = [(25, 50), (100, 150), (400, 400)];
pub(crate) const GOAL_DIST: [(u32, u32); 3] = [(1000, 100), (3000, 250), (8000, 500)];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Profile {
    pub(crate) bank: u32,
    pub(crate) skins_owned: u16,
    pub(crate) trails_owned: u16,
    pub(crate) skin: u8,
    pub(crate) trail: u8,
    /// [magnet time, coin value, near-miss bonus, gentle start]
    pub(crate) upgrades: [u8; 4],
    pub(crate) lifetime_coins: u32,
    pub(crate) lifetime_near: u32,
    pub(crate) lifetime_boosts: u32,
    pub(crate) lifetime_dist: u32,
    pub(crate) goals_claimed: u16,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            bank: 0,
            skins_owned: 0b0001,
            trails_owned: 0b001,
            skin: 0,
            trail: 0,
            upgrades: [0; 4],
            lifetime_coins: 0,
            lifetime_near: 0,
            lifetime_boosts: 0,
            lifetime_dist: 0,
            goals_claimed: 0,
        }
    }
}

impl Profile {
    pub(crate) fn sim_config(&self) -> SimConfig {
        SimConfig {
            magnet_duration: 6.0 + self.upgrades[0] as f32 * 2.0,
            coin_score: 25 + self.upgrades[1] as u32 * 10,
            near_score: 15 + self.upgrades[2] as u32 * 10,
            start_speed: (START_SPEED - self.upgrades[3] as f32 * 0.4).max(6.8),
        }
    }

    /// Buy (when affordable) and equip a ball skin; equip when owned.
    /// Returns true when anything changed.
    pub(crate) fn tap_skin(&mut self, i: usize) -> bool {
        if i >= SKIN_PRICES.len() {
            return false;
        }
        if self.skins_owned & (1 << i) != 0 {
            if self.skin as usize == i {
                return false;
            }
            self.skin = i as u8;
            return true;
        }
        let price = SKIN_PRICES[i];
        if self.bank < price {
            return false;
        }
        self.bank -= price;
        self.skins_owned |= 1 << i;
        self.skin = i as u8;
        true
    }

    pub(crate) fn tap_trail(&mut self, i: usize) -> bool {
        if i >= TRAIL_PRICES.len() {
            return false;
        }
        if self.trails_owned & (1 << i) != 0 {
            if self.trail as usize == i {
                return false;
            }
            self.trail = i as u8;
            return true;
        }
        let price = TRAIL_PRICES[i];
        if self.bank < price {
            return false;
        }
        self.bank -= price;
        self.trails_owned |= 1 << i;
        self.trail = i as u8;
        true
    }

    pub(crate) fn tap_upgrade(&mut self, i: usize) -> bool {
        if i >= self.upgrades.len() {
            return false;
        }
        let level = self.upgrades[i];
        if level >= UPGRADE_MAX[i] {
            return false;
        }
        let cost = UPGRADE_COSTS[i][level as usize];
        if self.bank < cost {
            return false;
        }
        self.bank -= cost;
        self.upgrades[i] += 1;
        true
    }

    /// Bank a finished run: coins go to the bank, lifetime stats grow and
    /// newly crossed goal tiers pay out. Returns the total goal reward.
    pub(crate) fn apply_run(&mut self, coins: u32, near: u32, boosts: u32, dist: f32) -> u32 {
        self.bank += coins;
        self.lifetime_coins += coins;
        self.lifetime_near += near;
        self.lifetime_boosts += boosts;
        self.lifetime_dist += dist as u32;
        let mut granted = 0;
        let mut check = |bit: u16, reached: bool, reward: u32, granted: &mut u32| {
            if reached && self.goals_claimed & (1 << bit) == 0 {
                self.goals_claimed |= 1 << bit;
                *granted += reward;
            }
        };
        for (k, &(threshold, reward)) in GOAL_COINS.iter().enumerate() {
            check(k as u16, self.lifetime_coins >= threshold, reward, &mut granted);
        }
        for (k, &(threshold, reward)) in GOAL_NEAR.iter().enumerate() {
            check(
                3 + k as u16,
                self.lifetime_near >= threshold,
                reward,
                &mut granted,
            );
        }
        for (k, &(threshold, reward)) in GOAL_DIST.iter().enumerate() {
            check(
                6 + k as u16,
                self.lifetime_dist >= threshold,
                reward,
                &mut granted,
            );
        }
        self.bank += granted;
        granted
    }

    pub(crate) fn serialize(&self) -> String {
        format!(
            "bank={}\nskins={}\ntrails={}\nskin={}\ntrail={}\nup={},{},{},{}\nlife_coins={}\nlife_near={}\nlife_boosts={}\nlife_dist={}\ngoals={}\n",
            self.bank,
            self.skins_owned,
            self.trails_owned,
            self.skin,
            self.trail,
            self.upgrades[0],
            self.upgrades[1],
            self.upgrades[2],
            self.upgrades[3],
            self.lifetime_coins,
            self.lifetime_near,
            self.lifetime_boosts,
            self.lifetime_dist,
            self.goals_claimed,
        )
    }

    pub(crate) fn parse(text: &str) -> Profile {
        let mut p = Profile::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let num = |s: &str| s.trim().parse::<u32>().ok();
            match key {
                "bank" => {
                    if let Some(v) = num(value) {
                        p.bank = v;
                    }
                }
                "skins" => {
                    if let Some(v) = num(value) {
                        p.skins_owned = v as u16;
                    }
                }
                "trails" => {
                    if let Some(v) = num(value) {
                        p.trails_owned = v as u16;
                    }
                }
                "skin" => {
                    if let Some(v) = num(value) {
                        p.skin = (v as u8).min(3);
                    }
                }
                "trail" => {
                    if let Some(v) = num(value) {
                        p.trail = (v as u8).min(2);
                    }
                }
                "up" => {
                    let parts: Vec<u32> = value.split(',').filter_map(num).collect();
                    for (i, v) in parts.iter().enumerate().take(4) {
                        p.upgrades[i] = (*v as u8).min(UPGRADE_MAX[i]);
                    }
                }
                "life_coins" => {
                    if let Some(v) = num(value) {
                        p.lifetime_coins = v;
                    }
                }
                "life_near" => {
                    if let Some(v) = num(value) {
                        p.lifetime_near = v;
                    }
                }
                "life_boosts" => {
                    if let Some(v) = num(value) {
                        p.lifetime_boosts = v;
                    }
                }
                "life_dist" => {
                    if let Some(v) = num(value) {
                        p.lifetime_dist = v;
                    }
                }
                "goals" => {
                    if let Some(v) = num(value) {
                        p.goals_claimed = v as u16;
                    }
                }
                _ => {}
            }
        }
        p
    }
}

pub(crate) fn profile_path() -> std::path::PathBuf {
    std::env::temp_dir().join("redox_rollout_profile.txt")
}

pub(crate) fn load_profile() -> Profile {
    match std::fs::read_to_string(profile_path()) {
        Ok(text) => Profile::parse(&text),
        Err(_) => Profile::default(),
    }
}

pub(crate) fn save_profile(profile: &Profile) {
    let _ = std::fs::write(profile_path(), profile.serialize());
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn apply_run_grants_goals_once() {
        let mut p = Profile::default();
        // 150 coins, 30 near misses, 1200 m: coins-100 (+50), near-25 (+50),
        // dist-1000 (+100) tiers cross; bank = coins + 200 goal reward.
        let granted = p.apply_run(150, 30, 0, 1200.0);
        assert_eq!(granted, 200);
        assert_eq!(p.bank, 350);
        assert_eq!(p.apply_run(0, 0, 0, 0.0), 0, "tiers pay out once");
    }

    #[test]
    fn shop_buy_equip_and_upgrade() {
        let mut p = Profile::default();
        assert!(!p.tap_skin(1), "cannot afford skin 1 yet");
        p.bank = 500;
        assert!(p.tap_skin(1));
        assert_eq!(p.skin, 1);
        assert_eq!(p.bank, 400);
        assert!(p.tap_upgrade(0));
        assert_eq!(p.upgrades[0], 1);
        assert_eq!(p.bank, 400 - UPGRADE_COSTS[0][0]);
        assert_eq!(p.sim_config().magnet_duration, 8.0);
        p.upgrades[3] = UPGRADE_MAX[3];
        assert!(!p.tap_upgrade(3), "maxed upgrade refuses");
        assert_eq!(p.sim_config().start_speed, (START_SPEED - 0.8).max(6.8));
    }

    #[test]
    fn profile_roundtrip() {
        let mut p = Profile::default();
        p.bank = 777;
        p.skins_owned = 0b0101;
        p.trails_owned = 0b011;
        p.skin = 2;
        p.trail = 1;
        p.upgrades = [1, 2, 0, 1];
        p.lifetime_coins = 1234;
        p.goals_claimed = 0b101;
        assert_eq!(Profile::parse(&p.serialize()), p);
    }
}
