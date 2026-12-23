//! The settings the app reads, in one place: each with its key (v1's, where v1
//! had one), its default and its bounds, so every screen reads the same value
//! and a stored value out of range is never used.

use bl_core::dictionary::{DEFAULT_ORDER, Source};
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

/// The voice's loudness, 0 to 1 (this app's own key).
pub const VOLUME_KEY: &str = "ttsVolume";

/// Requests open at once to Fish Audio: the account's plan allows this many.
pub const FISH_CONCURRENCY_KEY: &str = "fishConcurrency";

/// The dictionary's sources, first to last, as their keys joined by commas.
pub const DICTIONARY_KEY: &str = "dictionaryOrder";

pub fn dictionary_order(store: &Store) -> [Source; 3] {
    let stored = store.setting(DICTIONARY_KEY).ok().flatten().unwrap_or_default();
    let order: Vec<Source> = stored.split(',').filter_map(Source::from_key).collect();
    <[Source; 3]>::try_from(order)
        .ok()
        .filter(|o| DEFAULT_ORDER.iter().all(|s| o.contains(s)))
        .unwrap_or(DEFAULT_ORDER)
}

/// The next source for `place` (0 first, 1 second) in the direction `dir`.
/// The one it takes trades places with it; the second never takes the first's.
pub fn step_dictionary(store: &Store, place: usize, dir: i64) {
    let mut order = dictionary_order(store);
    let choices: Vec<Source> = DEFAULT_ORDER.into_iter().filter(|s| !order[..place].contains(s)).collect();
    let at = choices.iter().position(|s| *s == order[place]).unwrap_or(0) as i64;
    let next = choices[(at + dir).rem_euclid(choices.len() as i64) as usize];
    if let Some(from) = order.iter().position(|s| *s == next) {
        order.swap(place, from);
        let _ = store.set_setting(DICTIONARY_KEY, &order.map(Source::key).join(","));
    }
}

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

pub fn tts_volume(store: &Store) -> f32 {
    number(store, VOLUME_KEY).map(|v| v as f32).filter(|v| (0.0..=1.0).contains(v)).unwrap_or(1.0)
}

/// Kept in tenths, between silent and full.
pub fn set_tts_volume(store: &Store, v: f32) -> f32 {
    let v = ((v * 10.0).round() / 10.0).clamp(0.0, 1.0);
    let _ = store.set_setting(VOLUME_KEY, &v.to_string());
    v
}

pub fn fish_concurrency(store: &Store) -> usize {
    number(store, FISH_CONCURRENCY_KEY)
        .map(|n| n as usize)
        .filter(|n| (1..=bl_voice::fish::MAX_CONCURRENCY).contains(n))
        .unwrap_or(bl_voice::fish::DEFAULT_CONCURRENCY)
}

/// Stored and put in force at once.
pub fn set_fish_concurrency(store: &Store, n: i64) {
    let n = n.clamp(1, bl_voice::fish::MAX_CONCURRENCY as i64) as usize;
    let _ = store.set_setting(FISH_CONCURRENCY_KEY, &n.to_string());
    bl_voice::fish::set_concurrency(n);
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
        assert_eq!(tts_volume(&s), 1.0, "full until changed");
        assert_eq!(set_tts_volume(&s, 0.74), 0.7);
        assert_eq!(set_tts_volume(&s, -2.0), 0.0);
        assert_eq!(set_tts_volume(&s, 3.0), 1.0);
        assert_eq!(tts_volume(&s), 1.0);
    }
}
