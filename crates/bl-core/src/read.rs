//! What counts as read (v1's `reader/useChapterStudy.ts`, one definition, in
//! one place, called by everyone).
//!
//! Two questions, not one:
//!
//! - [`qualifies`]: was there reading worth spending on (generating study)?
//!   The chapter was open long enough **and** the reader got far enough. A
//!   stretch the voice read to the end only has to clear the session floor.
//! - [`reached_end`]: did the reader get to the end? That is what marks a
//!   stretch read.

use crate::session::MIN_SESSION_MS;

/// Below this the chapter was passed through, not read.
pub const MIN_DWELL_MS: i64 = 90_000;
/// And below this fraction it was skimmed.
pub const MIN_RATIO: f64 = 1.0 / 3.0;
/// The dwell a stretch the voice finished has to clear instead.
pub const HEARD_MIN_DWELL_MS: i64 = MIN_SESSION_MS;
/// The end of a stretch (not 1: a ratio sampled a hair short is still the end).
pub const END_RATIO: f64 = 0.98;

/// `dwell_ms`: reading time in the stretch; `furthest`: how far into it the
/// reader got, 0..1; `heard_all`: the voice ran out of sentences in it.
pub fn qualifies(dwell_ms: i64, furthest: f64, heard_all: bool) -> bool {
    let floor = if heard_all { HEARD_MIN_DWELL_MS.min(MIN_DWELL_MS) } else { MIN_DWELL_MS };
    dwell_ms >= floor && (heard_all || furthest >= MIN_RATIO)
}

pub fn reached_end(furthest: f64, heard_all: bool) -> bool {
    heard_all || furthest >= END_RATIO
}

/// How far into a paginated chapter the reader is, on page `page` of `pages`.
pub fn paged_ratio(page: usize, pages: usize) -> f64 {
    if pages == 0 { 0.0 } else { (page + 1) as f64 / pages as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glance_does_not_count() {
        assert!(!qualifies(60_000, 1.0, false), "too short");
        assert!(!qualifies(300_000, 0.2, false), "skimmed");
        assert!(qualifies(90_000, 1.0 / 3.0, false));
    }

    #[test]
    fn the_voice_finishing_a_short_stretch_counts() {
        assert!(qualifies(15_000, 0.1, true));
        assert!(!qualifies(14_999, 1.0, true), "under the session floor");
    }

    #[test]
    fn the_end() {
        assert!(reached_end(0.98, false));
        assert!(!reached_end(0.97, false));
        assert!(reached_end(0.0, true));
        assert_eq!(paged_ratio(24, 25), 1.0);
        assert!(reached_end(paged_ratio(49, 50), false));
    }
}
