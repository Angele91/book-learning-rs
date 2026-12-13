//! Reading against recall (v1's `reading-stats.md` §8 and §10b).
//!
//! Per chapter, the reading (pace, how much was heard, when it was read)
//! meets the first answers to its concepts: the first answer is the only one
//! given from the reading alone. Three splits, each a line, the share of
//! first answers that came back "again" on either side of it, and an `n`:
//!
//! - **speed** cuts at the median pace of the chapters that take part;
//! - **voice** cuts at half the time heard;
//! - **spacing** cuts at the median gap, in days, from reading to answering.
//!
//! A chapter takes part only with both halves: a timed reading and at least
//! one first answer. Nothing is a correlation coefficient.
//!
//! The lever: a chapter read faster than the line, when fast chapters came
//! back "again" clearly more often (ten points and half again more), has its
//! concepts' first interval cut to six tenths. Anything short of that is 1.

/// One chapter's two halves.
#[derive(Debug, Clone, PartialEq)]
pub struct ChapterLink {
    pub book_id: String,
    pub chapter_index: i64,
    /// Characters per minute of timed reading; `None` if nothing was timed.
    pub cpm: Option<f64>,
    /// Heard time over active time, 0..1.
    pub listened_share: f64,
    /// When it was read to the finish bar (else last open).
    pub read_at: Option<i64>,
    pub first_answered_at: Option<i64>,
    /// First answers to its concepts, and how many were "again".
    pub attempts: i64,
    pub again: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitKind {
    Speed,
    Voice,
    Spacing,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Side {
    /// Chapters on this side.
    pub n: usize,
    /// "Again" over first answers, summed (not a mean of chapter rates).
    pub again_rate: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    pub kind: SplitKind,
    pub n: usize,
    /// Enough chapters, and some on each side: only then is it a sentence.
    pub enough: bool,
    pub threshold: f64,
    pub above: Side,
    pub below: Side,
}

/// Chapters needed before a split is said.
pub const MIN_SPLIT_CHAPTERS: usize = 8;
const VOICE_THRESHOLD: f64 = 0.5;
const DAY_MS: f64 = 86_400_000.0;

/// How much sooner a fast chapter's concepts first come back.
pub const FAST_SCALE: f64 = 0.6;
const FAST_MIN_GAP: f64 = 0.1;
const FAST_MIN_RATIO: f64 = 1.5;
const RATE_EPSILON: f64 = 1e-9;

struct Row {
    value: f64,
    attempts: i64,
    again: i64,
}

fn side_of(rows: &[&Row]) -> Side {
    let attempts: i64 = rows.iter().map(|r| r.attempts).sum();
    let again: i64 = rows.iter().map(|r| r.again).sum();
    Side {
        n: rows.len(),
        again_rate: if attempts > 0 { again as f64 / attempts as f64 } else { 0.0 },
    }
}

fn split_of(kind: SplitKind, rows: &[Row], threshold: f64) -> Split {
    let above: Vec<&Row> = rows.iter().filter(|r| r.value > threshold).collect();
    let below: Vec<&Row> = rows.iter().filter(|r| r.value <= threshold).collect();
    Split {
        kind,
        n: rows.len(),
        enough: rows.len() >= MIN_SPLIT_CHAPTERS && !above.is_empty() && !below.is_empty(),
        threshold,
        above: side_of(&above),
        below: side_of(&below),
    }
}

fn median(mut xs: Vec<f64>) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    let m = xs.len() / 2;
    if xs.len() % 2 == 1 { xs[m] } else { (xs[m - 1] + xs[m]) / 2.0 }
}

/// The three splits, always in the order speed, voice, spacing.
pub fn recall_splits(links: &[ChapterLink]) -> [Split; 3] {
    let joined: Vec<&ChapterLink> = links
        .iter()
        .filter(|l| l.cpm.is_some_and(f64::is_finite) && l.attempts > 0)
        .collect();
    // More "again"s than answers is a row that lied: capped at every answer.
    let counts = |l: &ChapterLink| (l.attempts, l.again.clamp(0, l.attempts));
    let row = |value: f64, l: &ChapterLink| {
        let (attempts, again) = counts(l);
        Row { value, attempts, again }
    };
    let speed: Vec<Row> = joined.iter().map(|l| row(l.cpm.unwrap_or(0.0), l)).collect();
    let voice: Vec<Row> = joined
        .iter()
        .map(|l| row(if l.listened_share.is_finite() { l.listened_share } else { 0.0 }, l))
        .collect();
    // An answer before the last re-read is a gap of nothing, not dropped.
    let spacing: Vec<Row> = joined
        .iter()
        .filter_map(|l| {
            let (r, a) = (l.read_at?, l.first_answered_at?);
            Some(row(((a - r) as f64 / DAY_MS).max(0.0), l))
        })
        .collect();
    let speed_line = median(speed.iter().map(|r| r.value).collect());
    let spacing_line = median(spacing.iter().map(|r| r.value).collect());
    [
        split_of(SplitKind::Speed, &speed, speed_line),
        split_of(SplitKind::Voice, &voice, VOICE_THRESHOLD),
        split_of(SplitKind::Spacing, &spacing, spacing_line),
    ]
}

/// The first-interval scale the evidence supports for a chapter read at
/// `chapter_cpm`: [`FAST_SCALE`] or 1.
pub fn reading_lever(splits: &[Split], chapter_cpm: Option<f64>) -> f64 {
    let Some(speed) = splits.iter().find(|s| s.kind == SplitKind::Speed) else { return 1.0 };
    if !speed.enough {
        return 1.0;
    }
    let Some(cpm) = chapter_cpm.filter(|c| c.is_finite()) else { return 1.0 };
    if !speed.threshold.is_finite() || cpm <= speed.threshold {
        return 1.0;
    }
    let (fast, slow) = (speed.above.again_rate, speed.below.again_rate);
    if fast + RATE_EPSILON < slow + FAST_MIN_GAP || fast + RATE_EPSILON < slow * FAST_MIN_RATIO {
        return 1.0;
    }
    FAST_SCALE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(cpm: f64, listened: f64, gap_days: f64, attempts: i64, again: i64) -> ChapterLink {
        ChapterLink {
            book_id: "b".into(),
            chapter_index: 0,
            cpm: Some(cpm),
            listened_share: listened,
            read_at: Some(0),
            first_answered_at: Some((gap_days * DAY_MS) as i64),
            attempts,
            again,
        }
    }

    /// Eight chapters: four fast (again 4 in 10), four slow (again 1 in 10).
    fn fast_costs() -> Vec<ChapterLink> {
        let mut v = Vec::new();
        for i in 0..4 {
            v.push(link(2_000.0 + i as f64, 0.9, 1.0, 10, 4));
            v.push(link(1_000.0 + i as f64, 0.1, 5.0, 10, 1));
        }
        v
    }

    #[test]
    fn three_splits_with_sides_and_rates_from_answers() {
        let [speed, voice, spacing] = recall_splits(&fast_costs());
        assert!(speed.enough);
        assert_eq!((speed.above.n, speed.below.n), (4, 4));
        assert!((speed.above.again_rate - 0.4).abs() < 1e-9);
        assert!((speed.below.again_rate - 0.1).abs() < 1e-9);
        assert_eq!(voice.threshold, 0.5);
        assert!((voice.above.again_rate - 0.4).abs() < 1e-9, "the heard chapters are the fast ones here");
        assert_eq!(spacing.n, 8);
    }

    #[test]
    fn a_chapter_needs_both_halves_and_eight_to_be_said() {
        let mut links = fast_costs();
        links.truncate(7);
        assert!(!recall_splits(&links)[0].enough, "seven chapters say nothing");
        let mut untimed = fast_costs();
        untimed[0].cpm = None;
        untimed[1].attempts = 0;
        assert_eq!(recall_splits(&untimed)[0].n, 6);
        // All the same speed: no other side to hold the fast ones against.
        let same: Vec<_> = (0..8).map(|_| link(1_500.0, 0.0, 1.0, 10, 2)).collect();
        assert!(!recall_splits(&same)[0].enough);
    }

    #[test]
    fn the_lever_moves_only_fast_chapters_and_only_on_a_clear_cost() {
        let splits = recall_splits(&fast_costs());
        assert_eq!(reading_lever(&splits, Some(2_500.0)), FAST_SCALE);
        assert_eq!(reading_lever(&splits, Some(900.0)), 1.0, "a slow chapter keeps its interval");
        assert_eq!(reading_lever(&splits, None), 1.0, "an untimed chapter is not a fast one");
        // A small gap (5 in 20 against 4 in 20) is a mood, not evidence.
        let mut close = Vec::new();
        for i in 0..4 {
            close.push(link(2_000.0 + i as f64, 0.0, 1.0, 20, 5));
            close.push(link(1_000.0 + i as f64, 0.0, 1.0, 20, 4));
        }
        assert_eq!(reading_lever(&recall_splits(&close), Some(2_500.0)), 1.0);
        // Exactly ten points and half again (3 in 10 against 2 in 10) is
        // met: floating point must not decide it.
        let mut edge = Vec::new();
        for i in 0..4 {
            edge.push(link(2_000.0 + i as f64, 0.0, 1.0, 10, 3));
            edge.push(link(1_000.0 + i as f64, 0.0, 1.0, 10, 2));
        }
        assert_eq!(reading_lever(&recall_splits(&edge), Some(2_500.0)), FAST_SCALE);
        // Both bad (6 in 10 against 5 in 10): a bad week, not a cost of speed.
        let mut bad = Vec::new();
        for i in 0..4 {
            bad.push(link(2_000.0 + i as f64, 0.0, 1.0, 10, 6));
            bad.push(link(1_000.0 + i as f64, 0.0, 1.0, 10, 5));
        }
        assert_eq!(reading_lever(&recall_splits(&bad), Some(2_500.0)), 1.0);
    }
}
