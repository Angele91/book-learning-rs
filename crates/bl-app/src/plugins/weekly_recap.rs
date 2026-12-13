//! Your week: once a week the library offers a short deck of cards (time
//! listened, the highlight with a note, an idea mastered, the one that
//! resists).

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "weekly_recap",
    name: "Tu semana",
    about: "Una vez por semana, unas tarjetas con lo que leíste, tu mejor resaltado y las ideas que dominas y las que se resisten.",
    default_on: true,
};

/// One card of the deck.
#[derive(Debug, Clone, PartialEq)]
pub enum Card {
    /// Time, days, chapters, highlights, answers.
    Week { active_ms: i64, days: usize, chapters: i64, highlights: i64, answered: i64, right: i64 },
    Highlight { text: String, note: Option<String>, book: String },
    Mastered { claim: String, book: String, interval_days: f64 },
    Resists { claim: String, book: String, lapses: i64 },
}

const DAY: i64 = 86_400_000;

/// The last seven days, as cards; empty when nothing was read or answered.
pub fn deck(store: &bl_store::Store, now: i64, tz: i64) -> Vec<Card> {
    let since = now - 7 * DAY;
    let c = store.conn();
    let one = |sql: &str| c.query_row(sql, [since], |r| r.get::<_, i64>(0)).unwrap_or(0);
    let sessions: Vec<_> =
        store.session_rows().unwrap_or_default().into_iter().filter(|s| s.started_at >= since).collect();
    let active_ms: i64 = sessions.iter().map(|s| s.active_ms).sum();
    let days = sessions
        .iter()
        .map(|s| bl_core::stats::local_day_key(s.started_at, tz))
        .collect::<std::collections::HashSet<_>>()
        .len();
    let chapters = one("SELECT COUNT(DISTINCT book_id || chapter_index) FROM chapter_read WHERE marked_at >= ?1");
    let highlights = one("SELECT COUNT(*) FROM highlights WHERE created_at >= ?1");
    let answered = one("SELECT COUNT(*) FROM attempts WHERE answered_at >= ?1");
    let right = one("SELECT COUNT(*) FROM attempts WHERE answered_at >= ?1 AND grade <> 'again'");
    if active_ms == 0 && answered == 0 && highlights == 0 {
        return Vec::new();
    }
    let mut out = vec![Card::Week { active_ms, days, chapters, highlights, answered, right }];
    // The highlight: one with a note first, the latest.
    if let Ok(h) = c.query_row(
        "SELECT h.text, h.note, b.title FROM highlights h JOIN books b ON b.id = h.book_id
         WHERE h.created_at >= ?1 ORDER BY (h.note IS NOT NULL) DESC, h.created_at DESC LIMIT 1",
        [since],
        |r| Ok(Card::Highlight { text: r.get(0)?, note: r.get(1)?, book: r.get(2)? }),
    ) {
        out.push(h);
    }
    // Among ideas answered this week: the one furthest out, and the one
    // that failed most.
    if let Ok(m) = c.query_row(
        "SELECT k.claim, b.title, k.interval_days FROM concepts k JOIN books b ON b.id = k.book_id
         WHERE k.id IN (SELECT concept_id FROM attempts WHERE answered_at >= ?1) AND k.state = 'review'
         ORDER BY k.interval_days DESC LIMIT 1",
        [since],
        |r| Ok(Card::Mastered { claim: r.get(0)?, book: r.get(1)?, interval_days: r.get(2)? }),
    ) {
        out.push(m);
    }
    if let Ok(x) = c.query_row(
        "SELECT k.claim, b.title, k.lapses FROM concepts k JOIN books b ON b.id = k.book_id
         WHERE k.id IN (SELECT concept_id FROM attempts WHERE answered_at >= ?1) AND k.lapses > 0
         ORDER BY k.lapses DESC, k.due_at LIMIT 1",
        [since],
        |r| Ok(Card::Resists { claim: r.get(0)?, book: r.get(1)?, lapses: r.get(2)? }),
    ) {
        out.push(x);
    }
    out
}

/// The week it is, as a key («2026-12-07», its Monday): the deck shows by
/// itself once per week.
pub fn week_key(now: i64, tz: i64) -> String {
    let local = now + tz * 60_000 - 4 * 3_600_000;
    let monday = local.div_euclid(DAY) - (local.div_euclid(DAY) + 3).rem_euclid(7);
    bl_core::stats::local_day_key(monday * DAY + 12 * 3_600_000 - tz * 60_000, tz)
}

pub const SEEN_KEY: &str = "weekly_recap:seen";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_week_is_named_by_its_monday() {
        // Thursday 2026-12-10, 12:00 UTC.
        let now = 1_796_904_000_000;
        assert_eq!(week_key(now, 0), "2026-12-07");
        assert_eq!(week_key(now + 4 * DAY, 0), "2026-12-14", "the next Monday starts another");
    }

    #[test]
    fn nothing_read_is_no_deck() {
        let s = bl_store::Store::open_in_memory().unwrap();
        assert!(deck(&s, 1_796_904_000_000, 0).is_empty());
    }
}
