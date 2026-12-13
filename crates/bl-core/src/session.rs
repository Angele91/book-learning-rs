//! The reading clock: one accumulator per stretch of reading (v1's
//! `reader/session.ts`).
//!
//! Pure, and deliberately so: no clock of its own, no I/O. The reader calls
//! [`Session::tick`] on a timer and says whether reading is happening *now*;
//! everything that can be quietly and believably wrong about "how long did I
//! read" lives here, under test.
//!
//! The rules:
//!
//! - **It never subtracts two timestamps.** It adds one tick's worth of credit
//!   per tick in which reading happened, capped at the tick length (or a
//!   minute while the voice plays, since its ticks can come late), so a laptop
//!   that slept for an hour adds nothing.
//! - **Only the voice counts** (your rule, 2026-09-06: "si no se leyó por
//!   read aloud, nunca se leyó"): `active` is true only while the voice is
//!   actually sounding — not paused, not waiting for audio.
//! - A paragraph counts as **seen** after two consecutive active ticks on
//!   screen.
//! - A stretch shorter than [`MIN_SESSION_MS`] is not stored.
//! - On close, `active_ms <= ended_at - started_at` always holds.

use std::collections::{BTreeSet, HashMap};

pub const TICK_MS: i64 = 5_000;
pub const MIN_SESSION_MS: i64 = 15_000;
pub const SEEN_TICKS: u32 = 2;
pub const LISTEN_TICK_MS: i64 = 60_000;

/// One beat of the reader's timer.
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub now: i64,
    /// Reading is happening (the voice is sounding).
    pub active: bool,
    /// The voice is the reason (always the same as `active` in this app).
    pub listening: bool,
    /// Anchors of the paragraphs on screen.
    pub visible: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub book_id: String,
    pub chapter_index: i64,
    pub tz_offset_min: i64,
    pub started_at: i64,
    pub last_tick_at: i64,
    pub active_ms: i64,
    pub listened_ms: i64,
    runs: HashMap<String, u32>,
    pub seen: BTreeSet<String>,
    pub page_turns: i64,
    pub finished: bool,
}

/// What gets stored (v1's `reading_sessions` row, without what main derives).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionDraft {
    pub book_id: String,
    pub chapter_index: i64,
    pub started_at: i64,
    pub ended_at: i64,
    pub active_ms: i64,
    pub listened_ms: i64,
    pub seen: Vec<String>,
    pub page_turns: i64,
    pub tz_offset_min: i64,
    pub finished: bool,
}

impl Session {
    pub fn new(at: i64, book_id: &str, chapter_index: i64, tz_offset_min: i64) -> Self {
        Session {
            book_id: book_id.into(),
            chapter_index,
            tz_offset_min,
            started_at: at,
            last_tick_at: at,
            active_ms: 0,
            listened_ms: 0,
            runs: HashMap::new(),
            seen: BTreeSet::new(),
            page_turns: 0,
            finished: false,
        }
    }

    pub fn tick(&mut self, t: &Tick) {
        self.tick_with(t, TICK_MS);
    }

    pub fn tick_with(&mut self, t: &Tick, tick_ms: i64) {
        let elapsed = t.now - self.last_tick_at;
        let ceiling = if t.listening { tick_ms.max(LISTEN_TICK_MS) } else { tick_ms };
        let credit = if t.active { elapsed.clamp(0, ceiling) } else { 0 };
        self.last_tick_at = t.now;
        self.active_ms += credit;
        if t.listening {
            self.listened_ms += credit;
        }
        // Seen: on screen for SEEN_TICKS active ticks in a row.
        if !t.active {
            self.runs.clear();
            return;
        }
        let mut runs = HashMap::new();
        for id in &t.visible {
            let run = self.runs.get(id).copied().unwrap_or(0) + 1;
            runs.insert(id.clone(), run);
            if run >= SEEN_TICKS {
                self.seen.insert(id.clone());
            }
        }
        self.runs = runs;
    }

    pub fn note_page_turn(&mut self) {
        self.page_turns += 1;
    }

    pub fn note_finished(&mut self) {
        self.finished = true;
    }

    /// The row to store, or `None` if the stretch was too short to count.
    pub fn close(&self, at: i64) -> Option<SessionDraft> {
        self.close_with(at, MIN_SESSION_MS)
    }

    pub fn close_with(&self, at: i64, min_ms: i64) -> Option<SessionDraft> {
        if self.active_ms < min_ms {
            return None;
        }
        let started_at = self.started_at;
        let ended_at = started_at.max(at).max(self.last_tick_at);
        let active_ms = self.active_ms.min(ended_at - started_at);
        let listened_ms = self.listened_ms.min(active_ms);
        Some(SessionDraft {
            book_id: self.book_id.clone(),
            chapter_index: self.chapter_index,
            started_at,
            ended_at,
            active_ms,
            listened_ms,
            seen: self.seen.iter().cloned().collect(),
            page_turns: self.page_turns,
            tz_offset_min: self.tz_offset_min,
            finished: self.finished,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tick(now: i64, active: bool, visible: &[&str]) -> Tick {
        Tick {
            now,
            active,
            listening: active,
            visible: visible.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn credits_one_tick_per_active_tick() {
        let mut s = Session::new(0, "b", 0, 0);
        s.tick(&tick(5_000, true, &[]));
        s.tick(&tick(10_000, true, &[]));
        s.tick(&tick(15_000, false, &[]));
        assert_eq!(s.active_ms, 10_000);
        assert_eq!(s.listened_ms, 10_000);
    }

    #[test]
    fn a_long_gap_never_counts_more_than_the_ceiling() {
        // The laptop slept for an hour between two ticks while "playing".
        let mut s = Session::new(0, "b", 0, 0);
        s.tick(&tick(3_600_000, true, &[]));
        assert_eq!(s.active_ms, LISTEN_TICK_MS);
    }

    #[test]
    fn a_clock_that_goes_backwards_credits_nothing() {
        let mut s = Session::new(10_000, "b", 0, 0);
        s.tick(&tick(5_000, true, &[]));
        assert_eq!(s.active_ms, 0);
    }

    #[test]
    fn seen_needs_two_active_ticks_in_a_row() {
        let mut s = Session::new(0, "b", 0, 0);
        s.tick(&tick(5_000, true, &["b0001", "b0002"]));
        assert!(s.seen.is_empty());
        s.tick(&tick(10_000, false, &["b0001"]));
        s.tick(&tick(15_000, true, &["b0001"]));
        assert!(s.seen.is_empty(), "an inactive tick breaks the run");
        s.tick(&tick(20_000, true, &["b0001"]));
        assert_eq!(s.seen.iter().collect::<Vec<_>>(), vec!["b0001"]);
    }

    #[test]
    fn short_stretches_are_not_stored() {
        let mut s = Session::new(0, "b", 0, 0);
        s.tick(&tick(10_000, true, &[]));
        assert!(s.close(10_000).is_none());
        s.tick(&tick(15_000, true, &[]));
        assert!(s.close(15_000).is_some());
    }

    #[test]
    fn closed_rows_never_claim_more_than_the_wall_clock() {
        let mut s = Session::new(0, "b", 0, 0);
        s.tick_with(&tick(1_000, true, &[]), 60_000);
        s.active_ms = 50_000; // corrupted on purpose
        let d = s.close_with(20_000, 0).unwrap();
        assert!(d.active_ms <= d.ended_at - d.started_at);
        assert_eq!(d.active_ms, 20_000);
    }
}
