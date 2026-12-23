//! Reading statistics, derived from stored sessions (v1's
//! `shared/reading-stats.ts`): the local day with its 04:00 rollover, speed,
//! words, the streak, the calendar, coverage, the finish estimate and the
//! weekly pace.

use std::collections::{BTreeMap, HashMap, HashSet};

/// A local day starts at 04:00: reading at 1 a.m. belongs to the evening.
pub const DAY_ROLLOVER_HOURS: i64 = 4;
pub const DEFAULT_DAILY_GOAL_MS: i64 = 10 * 60_000;
const DAY_MS: i64 = 86_400_000;
const MINUTE_MS: f64 = 60_000.0;
const MIN_ETA_SESSIONS: i64 = 3;

/// One stored session, as statistics need it.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub book_id: String,
    pub started_at: i64,
    pub active_ms: i64,
    pub listened_ms: i64,
    pub chars_seen: i64,
    pub chars_new: i64,
    pub tz_offset_min: i64,
}

/// One local day.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Day {
    pub day: String,
    pub active_ms: i64,
    pub listened_ms: i64,
    pub chars_seen: i64,
    pub chars_new: i64,
    pub sessions: i64,
    pub books: i64,
}

pub fn median(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    let mut s = xs.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let mid = s.len() / 2;
    if s.len() % 2 == 1 { s[mid] } else { (s[mid - 1] + s[mid]) / 2.0 }
}

/// Days since 1970-01-01 → (year, month, day). (Howard Hinnant's algorithm.)
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (year, month, day) → days since 1970-01-01.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn key_of_days(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y}-{m:02}-{d:02}")
}

fn days_of_key(key: &str) -> Option<i64> {
    let mut it = key.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (it.next()??, it.next()??, it.next()??);
    Some(days_from_civil(y, m, d))
}

/// The local day a moment belongs to (`YYYY-MM-DD`), with the 04:00 rollover.
/// `tz_offset_min` is minutes east of UTC (v1 stored `-getTimezoneOffset()`).
pub fn local_day_key(at_ms: i64, tz_offset_min: i64) -> String {
    let shifted = at_ms + tz_offset_min * 60_000 - DAY_ROLLOVER_HOURS * 3_600_000;
    key_of_days(shifted.div_euclid(DAY_MS))
}

/// When the local day `at_ms` belongs to began (04:00 local time).
pub fn local_day_start(at_ms: i64, tz_offset_min: i64) -> i64 {
    let shifted = at_ms + tz_offset_min * 60_000 - DAY_ROLLOVER_HOURS * 3_600_000;
    shifted.div_euclid(DAY_MS) * DAY_MS + DAY_ROLLOVER_HOURS * 3_600_000 - tz_offset_min * 60_000
}

pub fn chars_per_word(language: &str) -> f64 {
    let primary = language
        .trim()
        .to_lowercase()
        .split(['-', '_'])
        .next()
        .unwrap_or("")
        .to_string();
    match primary.as_str() {
        "en" => 6.0,
        "es" => 6.1,
        "de" => 7.5,
        _ => 6.0,
    }
}

pub fn words_per_minute(cpm: f64, language: &str, measured: Option<f64>) -> i64 {
    if !cpm.is_finite() || cpm <= 0.0 {
        return 0;
    }
    let ratio = match measured {
        Some(m) if m.is_finite() && m > 0.0 => m,
        _ => chars_per_word(language),
    };
    (cpm / ratio).round() as i64
}

pub fn cpm_of(chars_seen: i64, active_ms: i64) -> f64 {
    if chars_seen <= 0 || active_ms <= 0 {
        return 0.0;
    }
    chars_seen as f64 / (active_ms as f64 / MINUTE_MS)
}

fn speed_samples(sessions: &[SessionRow]) -> Vec<f64> {
    sessions
        .iter()
        .filter(|s| s.active_ms > 0 && s.chars_seen > 0)
        .map(|s| cpm_of(s.chars_seen, s.active_ms))
        .filter(|c| *c > 0.0)
        .collect()
}

/// Sessions folded into local days (each by its own time zone).
pub fn days_of(sessions: &[SessionRow]) -> Vec<Day> {
    let mut by: BTreeMap<String, (Day, HashSet<String>)> = BTreeMap::new();
    for s in sessions {
        let key = local_day_key(s.started_at, s.tz_offset_min);
        let (d, books) = by.entry(key.clone()).or_insert_with(|| {
            (
                Day {
                    day: key,
                    ..Day::default()
                },
                HashSet::new(),
            )
        });
        d.active_ms += s.active_ms.max(0);
        d.listened_ms += s.listened_ms.max(0);
        d.chars_seen += s.chars_seen.max(0);
        d.chars_new += s.chars_new.max(0);
        d.sessions += 1;
        books.insert(s.book_id.clone());
        d.books = books.len() as i64;
    }
    by.into_values().map(|(d, _)| d).collect()
}

fn ms_by_day(days: &[Day]) -> HashMap<&str, i64> {
    let mut m = HashMap::new();
    for d in days {
        *m.entry(d.day.as_str()).or_insert(0) += d.active_ms.max(0);
    }
    m
}

/// Days in a row that met the goal, ending today (or yesterday, if today has
/// not been met *yet*: the streak is not lost at breakfast). Guarded days
/// neither count nor break it.
pub fn streak_of(days: &[Day], now: i64, tz: i64, goal_ms: i64, guarded: &HashSet<String>) -> i64 {
    let by = ms_by_day(days);
    let met = |k: &str| by.get(k).is_some_and(|ms| *ms >= goal_ms);
    let mut cursor = now;
    if !met(&local_day_key(cursor, tz)) {
        cursor -= DAY_MS;
    }
    let mut n = 0;
    loop {
        let key = local_day_key(cursor, tz);
        if met(&key) {
            n += 1;
        } else if !guarded.contains(&key) {
            break;
        }
        cursor -= DAY_MS;
    }
    n
}

/// Guarding a day is offered at most once in this many days.
pub const GUARD_EVERY_DAYS: i64 = 7;

/// The one missed day whose guarding would join two runs, if there is one.
pub fn day_to_guard(days: &[Day], now: i64, tz: i64, goal_ms: i64, guarded: &HashSet<String>) -> Option<String> {
    let by = ms_by_day(days);
    let met = |k: &str| by.get(k).is_some_and(|ms| *ms >= goal_ms);
    let key_at = |t: i64| local_day_key(t, tz);
    let mut cursor = now;
    if !met(&key_at(cursor)) {
        cursor -= DAY_MS;
    }
    while met(&key_at(cursor)) || guarded.contains(&key_at(cursor)) {
        cursor -= DAY_MS;
    }
    let gap = key_at(cursor);
    met(&key_at(cursor - DAY_MS)).then_some(gap)
}

/// The last `weeks * 7` local days, oldest first, empty days filled in.
pub fn calendar_days(days: &[Day], now: i64, tz: i64, weeks: i64) -> Vec<Day> {
    let span = weeks.max(0) * 7;
    let stored: HashMap<&str, &Day> = days.iter().map(|d| (d.day.as_str(), d)).collect();
    (0..span)
        .rev()
        .map(|i| {
            let day = local_day_key(now - i * DAY_MS, tz);
            stored.get(day.as_str()).map(|d| (*d).clone()).unwrap_or(Day {
                day,
                ..Day::default()
            })
        })
        .collect()
}

/// What the overview screen shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Overview {
    pub days: Vec<Day>,
    pub streak: i64,
    pub today_ms: i64,
    pub week_ms: i64,
    pub total_ms: i64,
    pub total_chars_new: i64,
    pub median_cpm: f64,
}

pub fn overview(sessions: &[SessionRow], now: i64, tz: i64, goal_ms: i64, guarded: &HashSet<String>) -> Overview {
    let days = days_of(sessions);
    let week: HashSet<String> = (0..7).map(|i| local_day_key(now - i * DAY_MS, tz)).collect();
    let today = local_day_key(now, tz);
    let (mut today_ms, mut week_ms, mut total_ms, mut chars_new) = (0, 0, 0, 0);
    for d in &days {
        let ms = d.active_ms.max(0);
        total_ms += ms;
        chars_new += d.chars_new.max(0);
        if week.contains(&d.day) {
            week_ms += ms;
        }
        if d.day == today {
            today_ms += ms;
        }
    }
    Overview {
        streak: streak_of(&days, now, tz, goal_ms, guarded),
        days,
        today_ms,
        week_ms,
        total_ms,
        total_chars_new: chars_new,
        median_cpm: median(&speed_samples(sessions)),
    }
}

/// One book's numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct BookStats {
    pub sessions: i64,
    pub chars_total: i64,
    /// Characters of the stretches set aside: out of the total, as v1 did.
    pub chars_skipped: i64,
    pub chars_covered: i64,
    pub median_cpm: Option<f64>,
}

/// The characters left to read for: the book less what was set aside.
fn chars_to_read(b: &BookStats) -> i64 {
    (b.chars_total - b.chars_skipped.max(0)).max(0)
}

pub fn coverage_of(b: &BookStats) -> f64 {
    let total = chars_to_read(b);
    if total <= 0 {
        return 0.0;
    }
    (b.chars_covered.max(0) as f64 / total as f64).min(1.0)
}

/// Days until the book is finished at the reader's pace, or `None` with too
/// little to go on.
pub fn eta_ms(b: &BookStats, median_daily_ms: f64) -> Option<i64> {
    let daily_ok = median_daily_ms.is_finite() && median_daily_ms > 0.0;
    if b.sessions < MIN_ETA_SESSIONS || !daily_ok || chars_to_read(b) <= 0 {
        return None;
    }
    let pace = b.median_cpm.filter(|p| *p > 0.0)?;
    let reading_ms = reading_ms((chars_to_read(b) - b.chars_covered.max(0)).max(0), pace);
    Some((reading_ms / median_daily_ms * DAY_MS as f64).round() as i64)
}

/// Time to read `chars` at `cpm` characters a minute.
pub fn reading_ms(chars: i64, cpm: f64) -> f64 {
    chars as f64 / cpm * MINUTE_MS
}

/// The reader's pace for one book (median characters a minute): in that book
/// once it has enough sessions (the finish estimate's rule), until then
/// across every book. `None` with too little to go on anywhere.
pub fn book_pace(sessions: &[SessionRow], book_id: &str) -> Option<f64> {
    let own: Vec<SessionRow> = sessions.iter().filter(|s| s.book_id == book_id).cloned().collect();
    let from = if (own.len() as i64) >= MIN_ETA_SESSIONS { &own[..] } else { sessions };
    if (from.len() as i64) < MIN_ETA_SESSIONS {
        return None;
    }
    Some(median(&speed_samples(from))).filter(|p| *p > 0.0)
}

/// Characters left from `page` (of `pages`, counted as unread) in `chapter`
/// and in the book: `(chapter, book)`. `chapters` holds each chapter's
/// length; the pages of a chapter are taken as equally long. Skipped chapters
/// further on don't count.
pub fn chars_left(chapters: &[i64], skipped: &HashSet<usize>, chapter: usize, page: usize, pages: usize) -> (i64, i64) {
    let unread = pages.saturating_sub(page) as f64 / pages.max(1) as f64;
    let here = (chapters.get(chapter).copied().unwrap_or(0) as f64 * unread).round() as i64;
    let later: i64 = chapters
        .iter()
        .enumerate()
        .skip(chapter + 1)
        .filter(|(i, _)| !skipped.contains(i))
        .map(|(_, c)| *c)
        .sum();
    (here, here + later)
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeekPace {
    /// The Monday that starts the week (`YYYY-MM-DD`).
    pub week: String,
    pub cpm: f64,
    pub listened_share: f64,
    pub active_ms: i64,
    pub sessions: i64,
}

fn monday_of(day_key: &str) -> Option<i64> {
    let days = days_of_key(day_key)?;
    // 1970-01-01 was a Thursday; Sunday = 0 as in JavaScript.
    let dow = (days + 4).rem_euclid(7);
    Some(days - (dow + 6) % 7)
}

/// The last `weeks` weeks, oldest first: median speed, how much was heard,
/// time and sessions.
pub fn weekly_pace(sessions: &[SessionRow], now: i64, tz: i64, weeks: i64) -> Vec<WeekPace> {
    let Some(this_monday) = monday_of(&local_day_key(now, tz)) else { return Vec::new() };
    #[derive(Default)]
    struct Bucket {
        active: i64,
        listened: i64,
        sessions: i64,
        cpms: Vec<f64>,
    }
    let mut buckets: HashMap<i64, Bucket> = HashMap::new();
    for s in sessions {
        let Some(m) = monday_of(&local_day_key(s.started_at, s.tz_offset_min)) else { continue };
        let b = buckets.entry(m).or_default();
        b.sessions += 1;
        b.active += s.active_ms.max(0);
        b.listened += s.listened_ms.max(0);
        if s.active_ms > 0 && s.chars_seen > 0 {
            b.cpms.push(cpm_of(s.chars_seen, s.active_ms));
        }
    }
    (0..weeks.max(0))
        .rev()
        .map(|i| {
            let m = this_monday - i * 7;
            let b = buckets.get(&m);
            WeekPace {
                week: key_of_days(m),
                cpm: b.map_or(0.0, |b| median(&b.cpms)),
                listened_share: b
                    .filter(|b| b.active > 0)
                    .map_or(0.0, |b| (b.listened as f64 / b.active as f64).min(1.0)),
                active_ms: b.map_or(0, |b| b.active),
                sessions: b.map_or(0, |b| b.sessions),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    fn day(key: &str, ms: i64) -> Day {
        Day {
            day: key.into(),
            active_ms: ms,
            ..Day::default()
        }
    }

    /// Values computed by v1's `localDayKey` in Node.
    #[test]
    fn local_day_matches_v1() {
        for (at, tz, v1) in V1_DAY_KEYS {
            assert_eq!(local_day_key(*at, *tz), *v1, "{at} {tz}");
        }
    }

    #[test]
    fn calendar_arithmetic_round_trips() {
        for d in [-1000, -1, 0, 1, 10_957, 20_796, 50_000] {
            let k = key_of_days(d);
            assert_eq!(days_of_key(&k), Some(d), "{k}");
        }
        assert_eq!(key_of_days(0), "1970-01-01");
        assert_eq!(monday_of("2026-12-09").map(key_of_days).as_deref(), Some("2026-12-07"));
        assert_eq!(monday_of("2026-12-07").map(key_of_days).as_deref(), Some("2026-12-07"));
        assert_eq!(monday_of("2026-12-13").map(key_of_days).as_deref(), Some("2026-12-07"));
    }

    #[test]
    fn the_streak_waits_for_today_and_keeps_guarded_days() {
        // now: 2026-12-09 12:00 UTC, tz 0.
        let now = 1_796_817_600_000;
        assert_eq!(local_day_key(now, 0), "2026-12-09");
        let days = vec![day("2026-12-06", 12 * MIN), day("2026-12-07", 10 * MIN), day("2026-12-08", 30 * MIN)];
        let none = HashSet::new();
        assert_eq!(streak_of(&days, now, 0, 10 * MIN, &none), 3, "today not met yet");
        let short = vec![day("2026-12-07", 10 * MIN), day("2026-12-08", 9 * MIN)];
        assert_eq!(streak_of(&short, now, 0, 10 * MIN, &none), 0, "yesterday under goal");
        let gap = vec![day("2026-12-05", 10 * MIN), day("2026-12-07", 10 * MIN), day("2026-12-08", 10 * MIN)];
        assert_eq!(streak_of(&gap, now, 0, 10 * MIN, &none), 2);
        assert_eq!(day_to_guard(&gap, now, 0, 10 * MIN, &none).as_deref(), Some("2026-12-06"));
        let guarded: HashSet<String> = ["2026-12-06".to_string()].into();
        assert_eq!(streak_of(&gap, now, 0, 10 * MIN, &guarded), 3);
    }

    #[test]
    fn speed_words_and_median() {
        assert_eq!(cpm_of(1_200, 60_000), 1_200.0);
        assert_eq!(cpm_of(0, 60_000), 0.0);
        assert_eq!(words_per_minute(1_220.0, "es-ES", None), 200);
        assert_eq!(words_per_minute(1_200.0, "en", Some(5.0)), 240);
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
    }

    #[test]
    fn overview_and_weeks() {
        let now = 1_796_817_600_000; // 2026-12-09 12:00 UTC
        let s = |at: i64, ms: i64, chars: i64| SessionRow {
            book_id: "b".into(),
            started_at: at,
            active_ms: ms,
            listened_ms: ms,
            chars_seen: chars,
            chars_new: chars,
            tz_offset_min: 0,
        };
        let sessions = vec![s(now - 1_000, 10 * MIN, 10_000), s(now - 3 * DAY_MS, 20 * MIN, 30_000)];
        let o = overview(&sessions, now, 0, 10 * MIN, &HashSet::new());
        assert_eq!((o.today_ms, o.week_ms, o.total_ms), (10 * MIN, 30 * MIN, 30 * MIN));
        assert_eq!(o.median_cpm, 1_250.0);
        let weeks = weekly_pace(&sessions, now, 0, 2);
        assert_eq!(weeks.len(), 2);
        assert_eq!(weeks[1].week, "2026-12-07");
        assert_eq!(weeks[1].sessions, 1, "the session on the 6th is last week's");
        assert_eq!(weeks[0].sessions, 1);
        assert_eq!(weeks[1].listened_share, 1.0);
    }

    #[test]
    fn eta_needs_three_sessions_and_a_pace() {
        let b = BookStats {
            sessions: 3,
            chars_total: 120_000,
            chars_skipped: 0,
            chars_covered: 60_000,
            median_cpm: Some(1_000.0),
        };
        // 60,000 chars at 1,000/min = 60 min; at 30 min a day = 2 days.
        assert_eq!(eta_ms(&b, 30.0 * MIN as f64), Some(2 * DAY_MS));
        assert_eq!(eta_ms(&BookStats { sessions: 2, ..b.clone() }, 30.0 * MIN as f64), None);
        assert_eq!(coverage_of(&b), 0.5);
    }

    #[test]
    fn time_left_in_the_chapter_and_the_book_follows_the_page() {
        let s = |book: &str, chars: i64| SessionRow {
            book_id: book.into(),
            started_at: 0,
            active_ms: MIN,
            listened_ms: MIN,
            chars_seen: chars,
            chars_new: chars,
            tz_offset_min: 0,
        };
        let mut sessions = vec![s("b", 900), s("other", 5_000)];
        assert_eq!(book_pace(&sessions, "b"), None, "two sessions are too little");
        sessions.push(s("other", 3_000));
        assert_eq!(book_pace(&sessions, "b"), Some(3_000.0), "a new book goes by the pace in every book");
        sessions.extend([s("b", 1_000), s("b", 1_100)]);
        assert_eq!(book_pace(&sessions, "b"), Some(1_000.0), "and by its own once it has enough");
        // Chapter 2 of 4 is skipped: not part of what is left.
        let chapters = [5_000, 8_000, 3_000, 4_000];
        let skipped: HashSet<usize> = [2].into();
        assert_eq!(chars_left(&chapters, &skipped, 1, 0, 4), (8_000, 12_000));
        let (chapter, book) = chars_left(&chapters, &skipped, 1, 3, 4);
        assert_eq!((chapter, book), (2_000, 6_000));
        assert_eq!(reading_ms(chapter, 1_000.0), 2.0 * MIN as f64);
        assert_eq!(reading_ms(book, 1_000.0), 6.0 * MIN as f64);
    }

    #[test]
    fn what_was_skipped_is_out_of_the_book() {
        // 120,000 chars, 30,000 set aside, 60,000 read: two thirds done, and
        // 30,000 left (30 min a day at 1,000/min = 1 day).
        let b = BookStats {
            sessions: 3,
            chars_total: 120_000,
            chars_skipped: 30_000,
            chars_covered: 60_000,
            median_cpm: Some(1_000.0),
        };
        assert!((coverage_of(&b) - 2.0 / 3.0).abs() < 1e-9);
        assert_eq!(eta_ms(&b, 30.0 * MIN as f64), Some(DAY_MS));
        // Everything that is left skipped: done.
        let all = BookStats { chars_covered: 90_000, ..b };
        assert_eq!(coverage_of(&all), 1.0);
    }

    // (at_ms, tz_offset_min, v1's localDayKey)
    const V1_DAY_KEYS: &[(i64, i64, &str)] = &V1_KEYS;
    include!("stats_v1_keys.rs");
}
