//! The settings the app reads, in one place: each with its key (v1's, where v1
//! had one), its default and its bounds, so every screen reads the same value
//! and a stored value out of range is never used.

use bl_store::Store;

/// Minutes a day that count as meeting the goal (v1's `readingDailyGoalMs`).
pub const GOAL_KEY: &str = "readingDailyGoalMs";
pub const GOAL_MINUTES: (i64, i64) = (5, 180);
/// Never-answered ideas started a day. This app's own key: v1's `studyNewPerDay`
/// (30, imported) is not read, because this app's cap of 20 was decided on its own
/// (2026-12-09) and must not change behind the reader's back.
pub const NEW_KEY: &str = "v2NewPerDay";
pub const NEW_DEFAULT: usize = 20;
pub const NEW_RANGE: (i64, i64) = (0, 100);
/// The voice's speed (v1's `ttsRate`).
pub const RATE_KEY: &str = "ttsRate";
pub const RATE_RANGE: (f32, f32) = (0.5, 3.0);

fn number(store: &Store, key: &str) -> Option<f64> {
    store
        .setting(key)
        .ok()
        .flatten()
        .and_then(|v| v.trim_matches('"').parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

pub fn daily_goal_ms(store: &Store) -> i64 {
    number(store, GOAL_KEY)
        .map(|ms| ms as i64)
        .filter(|ms| (GOAL_MINUTES.0 * 60_000..=GOAL_MINUTES.1 * 60_000).contains(ms))
        .unwrap_or(bl_core::stats::DEFAULT_DAILY_GOAL_MS)
}

pub fn set_daily_goal_minutes(store: &Store, minutes: i64) {
    let m = minutes.clamp(GOAL_MINUTES.0, GOAL_MINUTES.1);
    let _ = store.set_setting(GOAL_KEY, &(m * 60_000).to_string());
}

pub fn new_per_day(store: &Store) -> usize {
    number(store, NEW_KEY)
        .map(|n| n as i64)
        .filter(|n| (NEW_RANGE.0..=NEW_RANGE.1).contains(n))
        .map_or(NEW_DEFAULT, |n| n as usize)
}

pub fn set_new_per_day(store: &Store, n: i64) {
    let _ = store.set_setting(NEW_KEY, &n.clamp(NEW_RANGE.0, NEW_RANGE.1).to_string());
}

pub fn tts_rate(store: &Store) -> f32 {
    number(store, RATE_KEY)
        .map(|r| r as f32)
        .filter(|r| (RATE_RANGE.0..=RATE_RANGE.1).contains(r))
        .unwrap_or(1.5)
}

pub fn set_tts_rate(store: &Store, rate: f32) {
    let r = ((rate * 10.0).round() / 10.0).clamp(RATE_RANGE.0, RATE_RANGE.1);
    let _ = store.set_setting(RATE_KEY, &r.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_out_of_range_are_never_used_and_writes_are_clamped() {
        let s = Store::open_in_memory().unwrap();
        assert_eq!(daily_goal_ms(&s), bl_core::stats::DEFAULT_DAILY_GOAL_MS);
        assert_eq!(new_per_day(&s), NEW_DEFAULT);
        set_daily_goal_minutes(&s, 25);
        assert_eq!(daily_goal_ms(&s), 25 * 60_000);
        set_daily_goal_minutes(&s, 1_000);
        assert_eq!(daily_goal_ms(&s), GOAL_MINUTES.1 * 60_000);
        s.set_setting(NEW_KEY, "-3").unwrap();
        assert_eq!(new_per_day(&s), NEW_DEFAULT, "a stored value out of range is ignored");
        set_new_per_day(&s, 35);
        assert_eq!(new_per_day(&s), 35);
        set_tts_rate(&s, 1.74);
        assert_eq!(tts_rate(&s), 1.7);
        s.set_setting(RATE_KEY, "\"1.2\"").unwrap();
        assert_eq!(tts_rate(&s), 1.2, "v1 kept some values quoted");
    }
}
