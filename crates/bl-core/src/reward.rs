//! XP for an answer and the level it adds up to (v1's `shared/reward.ts` and
//! `shared/level.ts`). A miss pays nothing and costs nothing.

use crate::srs::{Grade, Tier};

pub const COMBO_MULTIPLIERS: [f64; 4] = [1.0, 1.5, 2.0, 3.0];
pub const CRITICAL_CHANCE: f64 = 0.1;
pub const CRITICAL_FACTOR: i64 = 3;
pub const LEVEL_STEP: i64 = 25;

pub fn base(tier: Tier) -> i64 {
    match tier {
        Tier::Recognise => 1,
        Tier::Recall => 2,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reward {
    pub xp: i64,
    pub multiplier: f64,
    /// Hits in a row after this answer.
    pub combo: u32,
    pub critical: bool,
}

/// `roll` in [0, 1): below `CRITICAL_CHANCE` triples the pay.
pub fn reward_for(base: i64, grade: Grade, prev_combo: u32, roll: f64) -> Reward {
    match grade {
        Grade::Again => Reward { xp: 0, multiplier: 1.0, combo: 0, critical: false },
        Grade::Hard => Reward { xp: base, multiplier: 1.0, combo: prev_combo, critical: false },
        Grade::Good | Grade::Easy => {
            let multiplier = COMBO_MULTIPLIERS[(prev_combo as usize).min(COMBO_MULTIPLIERS.len() - 1)];
            let critical = (0.0..CRITICAL_CHANCE).contains(&roll);
            let xp = (base as f64 * multiplier).round() as i64 * if critical { CRITICAL_FACTOR } else { 1 };
            Reward { xp, multiplier, combo: prev_combo + 1, critical }
        }
    }
}

/// XP needed to reach `level` from nothing.
pub fn xp_for_level(level: i64) -> i64 {
    let l = level.max(1);
    LEVEL_STEP * l * (l - 1) / 2
}

/// (level, xp into it, xp the level spans).
pub fn standing(xp: i64) -> (i64, i64, i64) {
    let xp = xp.max(0);
    let mut level = 1;
    while xp_for_level(level + 1) <= xp {
        level += 1;
    }
    let floor = xp_for_level(level);
    (level, xp - floor, xp_for_level(level + 1) - floor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_build_a_combo_and_a_miss_resets_it() {
        assert_eq!(reward_for(2, Grade::Good, 0, 0.5).xp, 2);
        assert_eq!(reward_for(2, Grade::Good, 1, 0.5).xp, 3);
        assert_eq!(reward_for(2, Grade::Good, 9, 0.5).xp, 6);
        assert_eq!(reward_for(2, Grade::Good, 0, 0.05).xp, 6, "critical");
        assert_eq!(reward_for(2, Grade::Again, 5, 0.0), Reward { xp: 0, multiplier: 1.0, combo: 0, critical: false });
        assert_eq!(reward_for(2, Grade::Hard, 3, 0.0).combo, 3, "hard keeps the combo, pays base");
    }

    #[test]
    fn levels_cost_more_each_time() {
        assert_eq!(standing(0), (1, 0, 25));
        assert_eq!(standing(25), (2, 0, 50));
        assert_eq!(standing(3706), (17, 306, 425));
    }
}
