//! Storing measured reading: sessions (with the characters seen and new),
//! sittings, chapters read; and reading them back for statistics.

use std::collections::{HashMap, HashSet};

use bl_core::{session::SessionDraft, stats::SessionRow};
use rusqlite::params;

use crate::{Result, Store};

/// A fresh id: the time in nanoseconds plus a process-wide counter, in hex.
/// Unique within this machine, which is all a local library needs.
pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("v2-{nanos:x}-{:x}", COUNTER.fetch_add(1, Ordering::Relaxed))
}

/// One book's stored numbers.
/// One chapter on the chapter map.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChapterStanding {
    pub seen_blocks: i64,
    pub read: bool,
    pub skipped: bool,
    pub concepts: i64,
    /// Concepts asked at the top tier (written recall).
    pub at_top: i64,
}

/// What the last page says about a book.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BookSummary {
    pub active_ms: i64,
    pub sittings: i64,
    pub highlights: i64,
    pub concepts_due: i64,
    pub finished: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BookTotals {
    pub book_id: String,
    pub active_ms: i64,
    pub listened_ms: i64,
    pub sessions: i64,
    pub chars_new: i64,
    pub last_read_at: Option<i64>,
}

impl Store {
    /// Stores a closed session. `block_chars` gives each anchor's text length
    /// (UTF-16 units, as v1 counted): chars seen are the seen paragraphs'
    /// lengths; chars new, those never seen before in this book. Updates
    /// `reading_seen` in the same transaction.
    pub fn record_session(
        &mut self,
        draft: &SessionDraft,
        block_chars: &HashMap<String, i64>,
    ) -> Result<String> {
        let id = new_id();
        self.transaction(|c| {
            let before: HashSet<String> = {
                let mut stmt = c.prepare(
                    "SELECT anchor_id FROM reading_seen WHERE book_id = ?1 AND chapter_index = ?2",
                )?;
                stmt.query_map(params![draft.book_id, draft.chapter_index], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            };
            let len = |a: &String| block_chars.get(a).copied().unwrap_or(0);
            let chars_seen: i64 = draft.seen.iter().map(len).sum();
            let chars_new: i64 = draft.seen.iter().filter(|a| !before.contains(*a)).map(len).sum();
            c.execute(
                "INSERT INTO reading_sessions (id, book_id, chapter_index, started_at, ended_at, active_ms,
                   listened_ms, chars_seen, chars_new, blocks_seen, mode, page_turns, marks_made, tz_offset_min, finished)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'paged', ?11, 0, ?12, ?13)",
                params![
                    id,
                    draft.book_id,
                    draft.chapter_index,
                    draft.started_at,
                    draft.ended_at,
                    draft.active_ms,
                    draft.listened_ms,
                    chars_seen,
                    chars_new,
                    draft.seen.len() as i64,
                    draft.page_turns,
                    draft.tz_offset_min,
                    draft.finished as i64
                ],
            )?;
            for anchor in &draft.seen {
                c.execute(
                    "INSERT INTO reading_seen (book_id, chapter_index, anchor_id, first_seen_at, last_seen_at, times)
                     VALUES (?1, ?2, ?3, ?4, ?4, 1)
                     ON CONFLICT(book_id, chapter_index, anchor_id)
                     DO UPDATE SET last_seen_at = MAX(last_seen_at, ?4), times = times + 1",
                    params![draft.book_id, draft.chapter_index, anchor, draft.ended_at],
                )?;
            }
            Ok(())
        })?;
        Ok(id)
    }

    /// Every session, for statistics.
    pub fn session_rows(&self) -> Result<Vec<SessionRow>> {
        let mut stmt = self.conn().prepare(
            "SELECT book_id, started_at, active_ms, listened_ms, chars_seen, chars_new, tz_offset_min
             FROM reading_sessions ORDER BY started_at",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SessionRow {
                book_id: r.get(0)?,
                started_at: r.get(1)?,
                active_ms: r.get(2)?,
                listened_ms: r.get(3)?,
                chars_seen: r.get(4)?,
                chars_new: r.get(5)?,
                tz_offset_min: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Per-book sums, most recently read first.
    pub fn book_totals(&self) -> Result<Vec<BookTotals>> {
        let mut stmt = self.conn().prepare(
            "SELECT book_id, SUM(active_ms), SUM(listened_ms), COUNT(*), SUM(chars_new), MAX(ended_at)
             FROM reading_sessions GROUP BY book_id ORDER BY MAX(ended_at) DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(BookTotals {
                book_id: r.get(0)?,
                active_ms: r.get(1)?,
                listened_ms: r.get(2)?,
                sessions: r.get(3)?,
                chars_new: r.get(4)?,
                last_read_at: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Opens a sitting row (heartbeats keep `ended_at` current).
    pub fn open_sitting(&self, id: &str, at: i64, book_id: Option<&str>, tz: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO sittings (id, started_at, ended_at, tz_offset_min, book_id) VALUES (?1, ?2, ?2, ?3, ?4)",
            params![id, at, tz, book_id],
        )?;
        Ok(())
    }

    /// A heartbeat, or the close (`outcome` = 'left' or 'short').
    pub fn update_sitting(&self, id: &str, at: i64, active_ms: i64, rests: i64, outcome: &str) -> Result<()> {
        self.conn().execute(
            "UPDATE sittings SET ended_at = MAX(ended_at, ?2), active_ms = MIN(?3, MAX(ended_at, ?2) - started_at),
               rests = ?4, outcome = ?5 WHERE id = ?1",
            params![id, at, active_ms, rests, outcome],
        )?;
        Ok(())
    }

    /// Marks a stretch read (`anchor_id` '' = the whole chapter file).
    pub fn mark_chapter_read(&self, book_id: &str, chapter: i64, anchor_id: &str, at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR IGNORE INTO chapter_read (book_id, chapter_index, anchor_id, marked_at) VALUES (?1, ?2, ?3, ?4)",
            params![book_id, chapter, anchor_id, at],
        )?;
        Ok(())
    }

    /// Chapters (files) with any stretch marked read.
    pub fn chapters_read(&self, book_id: &str) -> Result<HashSet<i64>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT DISTINCT chapter_index FROM chapter_read WHERE book_id = ?1")?;
        let rows = stmt.query_map([book_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes back "read" for a whole chapter file (every stretch in it).
    pub fn unmark_chapter_read(&self, book_id: &str, chapter: i64) -> Result<()> {
        self.conn().execute(
            "DELETE FROM chapter_read WHERE book_id = ?1 AND chapter_index = ?2",
            params![book_id, chapter],
        )?;
        Ok(())
    }

    /// Every stretch marked read: (chapter, anchor), `''` being the whole file.
    pub fn units_read(&self, book_id: &str) -> Result<HashSet<(i64, String)>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT chapter_index, anchor_id FROM chapter_read WHERE book_id = ?1")?;
        let rows = stmt.query_map([book_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every stretch set aside: (chapter, anchor), `''` being the whole file.
    pub fn units_skipped(&self, book_id: &str) -> Result<HashSet<(i64, String)>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT chapter_index, anchor_id FROM skip_units WHERE book_id = ?1")?;
        let rows = stmt.query_map([book_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One stretch read or not. Taking one back from a chapter marked read
    /// whole keeps the rest of it read: the whole-file mark becomes a mark
    /// on each of the chapter's other stretches (`keys`).
    pub fn set_unit_read(&self, book_id: &str, chapter: i64, key: &str, read: bool, keys: &[String], at: i64) -> Result<()> {
        if read {
            return self.mark_chapter_read(book_id, chapter, key, at);
        }
        let whole: bool = self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM chapter_read WHERE book_id = ?1 AND chapter_index = ?2 AND anchor_id = '')",
            params![book_id, chapter],
            |r| r.get(0),
        )?;
        self.conn().execute(
            "DELETE FROM chapter_read WHERE book_id = ?1 AND chapter_index = ?2 AND anchor_id IN (?3, '')",
            params![book_id, chapter, key],
        )?;
        if whole && !key.is_empty() {
            for k in keys.iter().filter(|k| k.as_str() != key) {
                self.mark_chapter_read(book_id, chapter, k, at)?;
            }
        }
        Ok(())
    }

    /// One stretch set aside or taken back; as with reading, taking one back
    /// from a chapter skipped whole leaves the others skipped.
    pub fn set_unit_skipped(
        &self,
        book_id: &str,
        chapter: i64,
        key: &str,
        skipped: bool,
        others: &[(String, i64)],
        chars: i64,
        at: i64,
    ) -> Result<()> {
        if skipped {
            self.conn().execute(
                "INSERT INTO skip_units (book_id, chapter_index, anchor_id, chars, skipped_at)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(book_id, chapter_index, anchor_id) DO NOTHING",
                params![book_id, chapter, key, chars, at],
            )?;
            return Ok(());
        }
        let whole: bool = self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM skip_units WHERE book_id = ?1 AND chapter_index = ?2 AND anchor_id = '')",
            params![book_id, chapter],
            |r| r.get(0),
        )?;
        self.conn().execute(
            "DELETE FROM skip_units WHERE book_id = ?1 AND chapter_index = ?2 AND anchor_id IN (?3, '')",
            params![book_id, chapter, key],
        )?;
        if whole && !key.is_empty() {
            for (k, c) in others.iter().filter(|(k, _)| k.as_str() != key) {
                self.set_unit_skipped(book_id, chapter, k, true, &[], *c, at)?;
            }
        }
        Ok(())
    }

    /// Sets a whole chapter file aside (`anchor_id` ''); the first skip stands.
    pub fn skip_chapter(&self, book_id: &str, chapter: i64, chars: i64, at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO skip_units (book_id, chapter_index, anchor_id, chars, skipped_at)
             VALUES (?1, ?2, '', ?3, ?4) ON CONFLICT(book_id, chapter_index, anchor_id) DO NOTHING",
            params![book_id, chapter, chars, at],
        )?;
        Ok(())
    }

    pub fn unskip_chapter(&self, book_id: &str, chapter: i64) -> Result<()> {
        self.conn().execute(
            "DELETE FROM skip_units WHERE book_id = ?1 AND chapter_index = ?2 AND anchor_id = ''",
            params![book_id, chapter],
        )?;
        Ok(())
    }

    /// The characters set aside in a book, to leave out of its total.
    pub fn skipped_chars(&self, book_id: &str) -> Result<i64> {
        Ok(self.conn().query_row(
            "SELECT COALESCE(SUM(chars), 0) FROM skip_units WHERE book_id = ?1",
            [book_id],
            |r| r.get(0),
        )?)
    }

    /// A book's reading, for the last page: time, sittings that touched it,
    /// highlights, and concepts waiting to be answered.
    pub fn book_summary(&self, book_id: &str, now: i64) -> Result<BookSummary> {
        let c = self.conn();
        let active_ms: i64 = c.query_row(
            "SELECT COALESCE(SUM(active_ms), 0) FROM reading_sessions WHERE book_id = ?1",
            [book_id],
            |r| r.get(0),
        )?;
        let sittings: i64 = c.query_row(
            "SELECT COUNT(*) FROM sittings s WHERE EXISTS (
               SELECT 1 FROM reading_sessions r WHERE r.book_id = ?1
                 AND r.started_at < s.ended_at AND r.ended_at > s.started_at)",
            [book_id],
            |r| r.get(0),
        )?;
        let highlights: i64 =
            c.query_row("SELECT COUNT(*) FROM highlights WHERE book_id = ?1", [book_id], |r| r.get(0))?;
        let concepts_due: i64 = c.query_row(
            "SELECT COUNT(*) FROM concepts WHERE book_id = ?1 AND suspended = 0 AND due_at <= ?2",
            params![book_id, now],
            |r| r.get(0),
        )?;
        let finished: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM book_finished WHERE book_id = ?1)",
            [book_id],
            |r| r.get(0),
        )?;
        Ok(BookSummary { active_ms, sittings, highlights, concepts_due, finished })
    }

    /// Each chapter's reading met with the first answers to its concepts
    /// (v1's `recall()`): the input of `bl_core::recall`.
    pub fn recall_links(&self) -> Result<Vec<bl_core::recall::ChapterLink>> {
        let c = self.conn();
        // The recall half: first answers only, ranked so two answers in the
        // same millisecond cannot both be first.
        let mut answered = std::collections::HashMap::new();
        {
            let mut stmt = c.prepare(
                "WITH firsts AS (
                   SELECT concept_id, grade, answered_at,
                          ROW_NUMBER() OVER (PARTITION BY concept_id ORDER BY answered_at, id) AS nth
                   FROM attempts)
                 SELECT k.book_id, k.chapter_index, COUNT(*),
                        SUM(CASE WHEN f.grade = 'again' THEN 1 ELSE 0 END), MIN(f.answered_at)
                 FROM concepts k JOIN firsts f ON f.concept_id = k.id AND f.nth = 1
                 GROUP BY k.book_id, k.chapter_index",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(((r.get::<_, String>(0)?, r.get::<_, i64>(1)?), (r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?)))
            })?;
            for row in rows {
                let (k, v) = row?;
                answered.insert(k, v);
            }
        }
        // The reading half: pace over timed sittings, share heard, and when
        // it was read to the finish bar (else last open).
        let mut stmt = c.prepare(
            "SELECT book_id, chapter_index,
                    SUM(CASE WHEN active_ms > 0 THEN chars_seen ELSE 0 END), SUM(active_ms), SUM(listened_ms),
                    MAX(CASE WHEN finished = 1 THEN ended_at END), MAX(ended_at)
             FROM reading_sessions GROUP BY book_id, chapter_index",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<i64>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (book_id, chapter_index, timed, active, listened, finished_at, ended_at) = row?;
            let a = answered.get(&(book_id.clone(), chapter_index));
            out.push(bl_core::recall::ChapterLink {
                book_id,
                chapter_index,
                cpm: (active > 0).then(|| timed as f64 / (active as f64 / 60_000.0)),
                listened_share: if active > 0 { listened as f64 / active as f64 } else { 0.0 },
                read_at: finished_at.or(ended_at),
                first_answered_at: a.map(|a| a.2),
                attempts: a.map_or(0, |a| a.0),
                again: a.map_or(0, |a| a.1),
            });
        }
        Ok(out)
    }

    /// Each chapter's standing, for the chapter map: paragraphs seen, read
    /// or skipped, concepts and how many stand at the top tier (recall).
    pub fn chapter_standing(&self, book_id: &str) -> Result<std::collections::HashMap<i64, ChapterStanding>> {
        let c = self.conn();
        let mut out: std::collections::HashMap<i64, ChapterStanding> = Default::default();
        let mut stmt = c.prepare(
            "SELECT chapter_index, COUNT(*) FROM reading_seen WHERE book_id = ?1 GROUP BY chapter_index",
        )?;
        for row in stmt.query_map([book_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (ch, n) = row?;
            out.entry(ch).or_default().seen_blocks = n;
        }
        for ch in self.chapters_read(book_id)? {
            out.entry(ch).or_default().read = true;
        }
        for ch in self.skipped_chapters(book_id)? {
            out.entry(ch).or_default().skipped = true;
        }
        let mut stmt = c.prepare(
            "SELECT chapter_index, COUNT(*), SUM(CASE WHEN tier = 'recall' THEN 1 ELSE 0 END)
             FROM concepts WHERE book_id = ?1 AND suspended = 0 GROUP BY chapter_index",
        )?;
        for row in stmt.query_map([book_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))? {
            let (ch, n, top) = row?;
            let e = out.entry(ch).or_default();
            e.concepts = n;
            e.at_top = top;
        }
        Ok(out)
    }

    /// Days the streak was kept through.
    pub fn guarded_days(&self) -> Result<HashSet<String>> {
        let mut stmt = self.conn().prepare("SELECT day_key FROM streak_guards")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// When a day was last guarded, if ever.
    pub fn last_guard_at(&self) -> Result<Option<i64>> {
        Ok(self.conn().query_row("SELECT MAX(at) FROM streak_guards", [], |r| r.get(0))?)
    }

    pub fn guard_day(&self, day_key: &str, at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR IGNORE INTO streak_guards (day_key, at) VALUES (?1, ?2)",
            params![day_key, at],
        )?;
        Ok(())
    }

    /// Chapters set aside whole.
    pub fn skipped_chapters(&self, book_id: &str) -> Result<HashSet<i64>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT chapter_index FROM skip_units WHERE book_id = ?1 AND anchor_id = ''")?;
        let rows = stmt.query_map([book_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Book, upsert_book};

    fn store() -> Store {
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
                spine_count: 3,
            },
        )
        .unwrap();
        s
    }

    fn draft(seen: &[&str], at: i64) -> SessionDraft {
        SessionDraft {
            book_id: "b".into(),
            chapter_index: 1,
            started_at: at,
            ended_at: at + 60_000,
            active_ms: 60_000,
            listened_ms: 60_000,
            seen: seen.iter().map(|s| s.to_string()).collect(),
            page_turns: 2,
            tz_offset_min: -360,
            finished: false,
        }
    }

    #[test]
    fn chars_new_counts_only_paragraphs_never_seen_before() {
        let mut s = store();
        let lens: HashMap<String, i64> = [("b0001".into(), 100), ("b0002".into(), 50), ("b0003".into(), 7)].into();
        s.record_session(&draft(&["b0001", "b0002"], 0), &lens).unwrap();
        s.record_session(&draft(&["b0002", "b0003"], 100_000), &lens).unwrap();
        let rows = s.session_rows().unwrap();
        assert_eq!((rows[0].chars_seen, rows[0].chars_new), (150, 150));
        assert_eq!((rows[1].chars_seen, rows[1].chars_new), (57, 7));
        let times: i64 = s
            .conn()
            .query_row("SELECT times FROM reading_seen WHERE anchor_id = 'b0002'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(times, 2);
        let totals = s.book_totals().unwrap();
        assert_eq!((totals[0].sessions, totals[0].chars_new, totals[0].active_ms), (2, 157, 120_000));
    }

    #[test]
    fn a_sitting_never_claims_more_than_its_wall_clock() {
        let s = store();
        s.open_sitting("s1", 1_000, Some("b"), 0).unwrap();
        s.update_sitting("s1", 11_000, 999_999, 1, "left").unwrap();
        let (active, outcome): (i64, String) = s
            .conn()
            .query_row("SELECT active_ms, outcome FROM sittings WHERE id = 's1'", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((active, outcome.as_str()), (10_000, "left"));
    }

    #[test]
    fn a_chapter_is_marked_read_once() {
        let s = store();
        s.mark_chapter_read("b", 2, "", 5).unwrap();
        s.mark_chapter_read("b", 2, "", 9).unwrap();
        assert_eq!(s.chapters_read("b").unwrap(), [2].into());
    }

    #[test]
    fn chapters_can_be_unread_skipped_and_unskipped() {
        let s = store();
        s.mark_chapter_read("b", 3, "", 1).unwrap();
        s.mark_chapter_read("b", 3, "x", 1).unwrap();
        s.mark_chapter_read("b", 4, "", 1).unwrap();
        s.unmark_chapter_read("b", 3).unwrap();
        assert_eq!(s.chapters_read("b").unwrap(), [4].into(), "every stretch of 3 is unread");
        s.skip_chapter("b", 5, 100, 1).unwrap();
        s.skip_chapter("b", 5, 999, 2).unwrap();
        assert_eq!(s.skipped_chapters("b").unwrap(), [5].into());
        let chars: i64 = s
            .conn()
            .query_row("SELECT chars FROM skip_units WHERE chapter_index = 5", [], |r| r.get(0))
            .unwrap();
        assert_eq!(chars, 100, "the first skip stands");
        s.unskip_chapter("b", 5).unwrap();
        assert!(s.skipped_chapters("b").unwrap().is_empty());
    }

    #[test]
    fn skipped_chars_and_guarded_days() {
        let s = store();
        s.skip_chapter("b", 2, 1200, 1).unwrap();
        s.skip_chapter("b", 7, 300, 1).unwrap();
        assert_eq!(s.skipped_chars("b").unwrap(), 1500);
        assert_eq!(s.last_guard_at().unwrap(), None);
        s.guard_day("2026-12-08", 50).unwrap();
        s.guard_day("2026-12-08", 60).unwrap();
        assert_eq!(s.guarded_days().unwrap(), ["2026-12-08".to_string()].into());
        assert_eq!(s.last_guard_at().unwrap(), Some(50), "the first guard of a day stands");
    }

    #[test]
    fn a_book_summary_counts_its_own_reading() {
        let s = store();
        let empty = s.book_summary("b", 10).unwrap();
        assert_eq!(empty, crate::reading::BookSummary::default());
        s.toggle_highlight("b", 1, "b0001", &(0..5), "texto", 1).unwrap();
        s.set_finished("b", true, 5).unwrap();
        let got = s.book_summary("b", 10).unwrap();
        assert_eq!((got.highlights, got.finished), (1, true));
    }

    #[test]
    fn chapter_standing_gathers_each_chapter() {
        let s = store();
        s.mark_chapter_read("b", 2, "", 1).unwrap();
        s.skip_chapter("b", 3, 10, 1).unwrap();
        let m = s.chapter_standing("b").unwrap();
        assert!(m[&2].read && !m[&2].skipped);
        assert!(m[&3].skipped);
        assert!(!m.contains_key(&4));
    }

    #[test]
    fn a_section_taken_back_from_a_whole_chapter_leaves_the_others() {
        let s = store();
        let keys = ["b0000".to_string(), "b0015".to_string(), "b0032".to_string()];
        s.mark_chapter_read("b", 5, "", 1).unwrap();
        s.set_unit_read("b", 5, "b0015", false, &keys, 2).unwrap();
        let read = s.units_read("b").unwrap();
        assert!(!read.contains(&(5, String::new())), "no longer read whole");
        assert!(read.contains(&(5, "b0000".into())) && read.contains(&(5, "b0032".into())));
        assert!(!read.contains(&(5, "b0015".into())));
        let others = [("b0000".to_string(), 10), ("b0015".to_string(), 20), ("b0032".to_string(), 30)];
        s.skip_chapter("b", 6, 60, 1).unwrap();
        s.set_unit_skipped("b", 6, "b0032", false, &others, 30, 2).unwrap();
        let skipped = s.units_skipped("b").unwrap();
        assert_eq!(skipped.len(), 2, "{skipped:?}");
        assert_eq!(s.skipped_chars("b").unwrap(), 30, "the others keep their own lengths");
        s.set_unit_skipped("b", 7, "b0001", true, &[], 5, 3).unwrap();
        assert!(s.units_skipped("b").unwrap().contains(&(7, "b0001".into())));
    }
}
