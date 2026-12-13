//! On closing a book: for a few seconds the library shows today's minutes
//! against the goal, the week's streak (guarded days included) and when the
//! book will be finished at the reader's pace.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "close_summary",
    name: "Resumen al cerrar",
    about: "Al volver a la biblioteca, unos segundos con tu meta del día, la racha de la semana y cuándo terminas el libro.",
    default_on: true,
};

/// One day of the week strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DayMark {
    Met,
    Guarded,
    Missed,
    /// Today, the goal not met yet.
    Open,
    /// Later this week.
    Ahead,
}

/// What the card shows.
#[derive(Debug, Clone)]
pub struct Summary {
    pub today_ms: i64,
    pub goal_ms: i64,
    pub streak: i64,
    /// Monday to Sunday of this week, with the day's initial.
    pub week: Vec<(&'static str, DayMark, bool)>,
    pub title: String,
    pub coverage: Option<f64>,
    pub eta_days: Option<f64>,
}

/// How long the card stays.
pub const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(9);

/// The week strip, Monday first: what each day was against the goal.
pub fn week(store: &bl_store::Store, now: i64, tz: i64) -> (Vec<(&'static str, DayMark, bool)>, i64, i64, i64) {
    use bl_core::stats::{local_day_key, overview};
    const DAY: i64 = 86_400_000;
    let goal = crate::prefs::daily_goal_ms(store);
    let sessions = store.session_rows().unwrap_or_default();
    let guarded = store.guarded_days().unwrap_or_default();
    let ov = overview(&sessions, now, tz, goal, &guarded);
    let by_day: std::collections::HashMap<&str, i64> = ov.days.iter().map(|d| (d.day.as_str(), d.active_ms)).collect();
    // Days since Monday, on the local calendar the day key uses.
    let today_key = local_day_key(now, tz);
    let weekday = {
        let local = now + tz * 60_000 - 4 * 3_600_000;
        // 1970-01-01 was a Thursday (index 3 with Monday = 0).
        ((local.div_euclid(DAY) + 3).rem_euclid(7)) as i64
    };
    let names = ["L", "M", "X", "J", "V", "S", "D"];
    let strip = (0..7)
        .map(|k| {
            let at = now + (k - weekday) * DAY;
            let key = local_day_key(at, tz);
            let ms = by_day.get(key.as_str()).copied().unwrap_or(0);
            let mark = if ms >= goal {
                DayMark::Met
            } else if guarded.contains(&key) {
                DayMark::Guarded
            } else if key == today_key {
                DayMark::Open
            } else if k > weekday {
                DayMark::Ahead
            } else {
                DayMark::Missed
            };
            (names[k as usize], mark, key == today_key)
        })
        .collect();
    (strip, ov.today_ms, goal, ov.streak)
}
