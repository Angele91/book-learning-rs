//! Measuring reading in the reader: wiring `bl_core::session` and
//! `bl_core::sitting` to the voice, and storing what they produce.
//!
//! The reader ticks this every `TICK_MS` whether or not the voice plays (a
//! pause must reset the clock, or the first tick after it would credit the
//! pause). Reading time is credited only while the voice is sounding.

use std::{
    cell::RefCell,
    collections::HashMap,
    rc::Rc,
    sync::OnceLock,
};

use bl_core::{
    session::{Session, Tick},
    sitting::{Sitting, SittingConfig},
};
use bl_store::{Store, reading::new_id};

/// Minutes east of UTC on this machine (v1's `-getTimezoneOffset()`).
pub fn tz_offset_min() -> i64 {
    static TZ: OnceLock<i64> = OnceLock::new();
    *TZ.get_or_init(|| {
        let out = std::process::Command::new("date").arg("+%z").output().ok();
        let s = out.and_then(|o| String::from_utf8(o.stdout).ok()).unwrap_or_default();
        let s = s.trim();
        // "+0130" / "-0600"
        if s.len() == 5 {
            let sign = if s.starts_with('-') { -1 } else { 1 };
            let h: i64 = s[1..3].parse().unwrap_or(0);
            let m: i64 = s[3..5].parse().unwrap_or(0);
            sign * (h * 60 + m)
        } else {
            0
        }
    })
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// How often the sitting row is updated while it runs.
const BEAT_MS: i64 = 30_000;

pub struct Measure {
    store: Rc<RefCell<Store>>,
    book_id: String,
    session: Option<Session>,
    /// Text length of each paragraph of the session's chapter (UTF-16 units).
    block_chars: HashMap<String, i64>,
    pub sitting: Sitting,
    pub config: SittingConfig,
    sitting_id: String,
    last_beat: i64,
    last_tick: i64,
}

impl Measure {
    pub fn new(store: Rc<RefCell<Store>>, book_id: String, config: SittingConfig) -> Self {
        let now = now_ms();
        let sitting_id = new_id();
        let _ = store
            .borrow()
            .open_sitting(&sitting_id, now, Some(&book_id), tz_offset_min());
        Measure {
            store,
            book_id,
            session: None,
            block_chars: HashMap::new(),
            sitting: Sitting::new(&config),
            config,
            sitting_id,
            last_beat: now,
            last_tick: now,
        }
    }

    /// One beat: `active` when the voice is sounding; `visible` are the
    /// anchors on the page; `chapter` the chapter on screen (a change closes
    /// the session and opens one for the new chapter).
    pub fn tick(
        &mut self,
        now: i64,
        active: bool,
        chapter: i64,
        visible: Vec<String>,
        block_chars: impl FnOnce() -> HashMap<String, i64>,
    ) {
        if self.session.as_ref().is_some_and(|s| s.chapter_index != chapter) {
            self.close_session(now);
        }
        if self.session.is_none() && active {
            // From the previous beat, as if the session had been open all
            // along (in v1 it opened with the chapter): the first beat of
            // listening is credited, not lost.
            let start = if self.last_tick < now { self.last_tick } else { now };
            self.session = Some(Session::new(start, &self.book_id, chapter, tz_offset_min()));
            self.block_chars = block_chars();
        }
        let before = self.session.as_ref().map_or(0, |s| s.active_ms);
        if let Some(s) = &mut self.session {
            s.tick(&Tick {
                now,
                active,
                listening: active,
                visible,
            });
        }
        let credited = self.session.as_ref().map_or(0, |s| s.active_ms) - before;
        self.sitting.credit(credited);
        self.sitting.tick_rest(now);
        self.last_tick = now;
        if now - self.last_beat >= BEAT_MS {
            self.beat(now, "open");
        }
    }

    pub fn note_page_turn(&mut self) {
        if let Some(s) = &mut self.session {
            s.note_page_turn();
        }
    }

    /// The voice read the chapter to its end: the session is a finishing one
    /// and the chapter is marked read.
    pub fn chapter_finished(&mut self, chapter: i64, now: i64) {
        if let Some(s) = &mut self.session {
            s.note_finished();
        }
        let _ = self
            .store
            .borrow()
            .mark_chapter_read(&self.book_id, chapter, "", now);
    }

    fn close_session(&mut self, now: i64) {
        if let Some(s) = self.session.take()
            && let Some(draft) = s.close(now)
        {
            let _ = self.store.borrow_mut().record_session(&draft, &self.block_chars);
        }
    }

    fn beat(&mut self, now: i64, outcome: &str) {
        self.last_beat = now;
        let _ = self.store.borrow().update_sitting(
            &self.sitting_id,
            now,
            self.sitting.active_ms,
            self.sitting.rests,
            outcome,
        );
    }

    /// Leaving the book (or the app): the session is stored, the sitting closed.
    pub fn close(&mut self) {
        let now = now_ms();
        self.close_session(now);
        let outcome = if self.sitting.active_ms < bl_core::session::MIN_SESSION_MS {
            "short"
        } else {
            "left"
        };
        self.beat(now, outcome);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bl_store::library::{Book, upsert_book};

    fn store() -> Rc<RefCell<Store>> {
        let s = Store::open_in_memory().unwrap();
        upsert_book(
            s.conn(),
            &Book {
                id: "b".into(),
                title: "T".into(),
                author: None,
                language: None,
                file_path: "/x".into(),
                cover_path: None,
                added_at: 0,
                last_opened_at: None,
                spine_count: 5,
            },
        )
        .unwrap();
        Rc::new(RefCell::new(s))
    }

    fn chars() -> HashMap<String, i64> {
        [("b0001".to_string(), 120), ("b0002".to_string(), 80)].into()
    }

    #[test]
    fn listening_is_stored_a_pause_is_not_and_a_chapter_change_closes_the_session() {
        let st = store();
        let mut m = Measure::new(st.clone(), "b".into(), SittingConfig::default());
        // The clock starts where the measure did, not a few milliseconds later.
        let t0 = m.last_tick;
        let page = || vec!["b0001".to_string(), "b0002".to_string()];
        // 30 s of listening, in 5 s beats.
        for k in 1..=6 {
            m.tick(t0 + k * 5_000, true, 2, page(), chars);
        }
        // A ten-minute pause, ticked as the app ticks it: inactive beats.
        for k in 7..=126 {
            m.tick(t0 + k * 5_000, false, 2, page(), chars);
        }
        // 10 s more listening, then the voice moves to chapter 3.
        for k in 127..=128 {
            m.tick(t0 + k * 5_000, true, 2, page(), chars);
        }
        m.chapter_finished(2, t0 + 128 * 5_000);
        m.tick(t0 + 129 * 5_000, true, 3, page(), chars);
        let rows = st.borrow().session_rows().unwrap();
        assert_eq!(rows.len(), 1, "chapter 2's session was stored on the change");
        assert_eq!(rows[0].active_ms, 40_000, "30 s + 10 s; the pause counts nothing");
        assert_eq!(rows[0].listened_ms, 40_000);
        assert_eq!((rows[0].chars_seen, rows[0].chars_new), (200, 200));
        assert!(st.borrow().chapters_read("b").unwrap().contains(&2));
        assert_eq!(m.sitting.active_ms, 45_000, "the sitting counts both chapters: 40 s + the 5 s already in chapter 3");
    }

    #[test]
    fn closing_stores_the_open_session_and_closes_the_sitting() {
        let st = store();
        let mut m = Measure::new(st.clone(), "b".into(), SittingConfig::default());
        let now = now_ms();
        for k in 1..=4 {
            m.tick(now + k * 5_000, true, 0, vec![], HashMap::new);
        }
        m.close();
        assert_eq!(st.borrow().session_rows().unwrap().len(), 1);
        let outcome: String = st
            .borrow()
            .conn()
            .query_row("SELECT outcome FROM sittings", [], |r| r.get(0))
            .unwrap();
        assert_eq!(outcome, "left");
    }

    #[test]
    fn the_machine_time_zone_is_read() {
        // Whatever it is, it is a whole number of minutes within ±14 h.
        assert!(tz_offset_min().abs() <= 14 * 60);
    }
}
