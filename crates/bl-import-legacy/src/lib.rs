//! `import-v1`: copies what this app keeps from v1's library (the original
//! Electron app, which is not public) into this app's store.
//!
//! v1's `library.db` is opened **read-only** and never written. The import can
//! run any number of times while v1 is still the daily reader: every step is
//! an upsert that leaves this app as it is when this app already knows better.
//!
//! What it copies:
//!
//! - M3: books, with their EPUB files and covers copied into this app's own folder;
//!   progress (whichever side is newer wins); finished dates (the first one
//!   wins); settings (v1's values, while this app has no settings screen of its own).
//! - M5: reading sessions, sittings and rests (rows v1 owns, by v1's ids:
//!   replaced, so a sitting v1 was still writing arrives in its final state);
//!   what was seen (merged: earliest first sight, latest last, most times);
//!   chapters read and stretches skipped (kept once).
//! - M6: generated indexes (`book_outline` and its meta).

pub mod highlights;
pub mod secrets;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use bl_store::{
    Store,
    library::{self, Book, Progress},
};
use rusqlite::{Connection, OpenFlags};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("v1 database: {0}")]
    V1(#[from] rusqlite::Error),
    #[error("store: {0}")]
    Store(#[from] bl_store::StoreError),
    #[error("copying {path}: {source}")]
    Copy {
        path: String,
        source: std::io::Error,
    },
}

/// What one run did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub books: usize,
    /// Rows copied per measurement table (M5), in table order.
    pub reading: Vec<(&'static str, usize)>,
    pub files_copied: usize,
    pub progress_updated: usize,
    pub finished: usize,
    pub settings: usize,
    /// M7: concepts (new or newer than this app's), answers and rules copied.
    pub concepts: usize,
    pub attempts: usize,
    pub rules: usize,
    /// Rewards (XP rows) copied.
    pub xp: usize,
    /// v1 examples kept as `context` (the rest named someone or ran long).
    pub contexts_kept: usize,
    /// v1 highlights placed on this app's text, and those whose words were not found.
    pub highlights: usize,
    pub highlights_unplaced: usize,
    /// Books whose EPUB was missing on disk (imported without a file).
    pub missing_files: Vec<String>,
}

/// v1's library folder on this Mac.
pub fn default_v1_dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var("HOME").ok()?)
        .join("Library/Application Support/book-learning");
    dir.join("library.db").exists().then_some(dir)
}

/// Copies `src` to `dst` unless a file of the same size is already there.
fn copy_if_changed(src: &Path, dst: &Path) -> Result<bool, ImportError> {
    let err = |e| ImportError::Copy {
        path: src.display().to_string(),
        source: e,
    };
    let same = match (std::fs::metadata(src), std::fs::metadata(dst)) {
        (Ok(a), Ok(b)) => a.len() == b.len(),
        _ => false,
    };
    if same {
        return Ok(false);
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(err)?;
    }
    std::fs::copy(src, dst).map_err(err)?;
    Ok(true)
}

/// Imports from `v1_dir` (the folder holding v1's `library.db`) into `store`,
/// copying files under `data_dir`.
pub fn import_v1(v1_dir: &Path, store: &mut Store, data_dir: &Path) -> Result<Report, ImportError> {
    let v1 = Connection::open_with_flags(
        v1_dir.join("library.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut report = Report::default();

    // Read everything first; then write it all in one transaction.
    let books: Vec<Book> = v1
        .prepare(
            "SELECT id, title, author, language, file_path, cover_path, added_at, last_opened_at, spine_count FROM books",
        )?
        .query_map([], |r| {
            Ok(Book {
                id: r.get(0)?,
                title: r.get(1)?,
                author: r.get::<_, Option<String>>(2)?.filter(|s| !s.is_empty()),
                language: r.get::<_, Option<String>>(3)?.filter(|s| !s.is_empty()),
                file_path: r.get(4)?,
                cover_path: r.get(5)?,
                added_at: r.get(6)?,
                last_opened_at: r.get(7)?,
                spine_count: r.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let progress: Vec<(String, Progress)> = v1
        .prepare("SELECT book_id, chapter_index, block_id, ratio, updated_at FROM progress")?
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                Progress {
                    chapter_index: r.get(1)?,
                    block_id: r.get(2)?,
                    ratio: r.get(3)?,
                    updated_at: r.get(4)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let finished: Vec<(String, i64)> = v1
        .prepare("SELECT book_id, finished_at FROM book_finished")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let settings: Vec<(String, String)> = v1
        .prepare("SELECT key, value FROM settings")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;

    // Files: each book's EPUB and cover into this app's folder, under the same id.
    let mut imported = Vec::with_capacity(books.len());
    for mut book in books {
        let epub_dst = data_dir.join("books").join(format!("{}.epub", book.id));
        let src = Path::new(&book.file_path);
        if src.exists() {
            if copy_if_changed(src, &epub_dst)? {
                report.files_copied += 1;
            }
            book.file_path = epub_dst.display().to_string();
        } else if epub_dst.exists() {
            book.file_path = epub_dst.display().to_string();
        } else {
            report.missing_files.push(book.title.clone());
        }
        if let Some(cover) = book.cover_path.take() {
            let src = Path::new(&cover);
            let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("img");
            let dst = data_dir.join("covers").join(format!("{}.{ext}", book.id));
            if src.exists() {
                if copy_if_changed(src, &dst)? {
                    report.files_copied += 1;
                }
                book.cover_path = Some(dst.display().to_string());
            } else if dst.exists() {
                book.cover_path = Some(dst.display().to_string());
            }
        }
        imported.push(book);
    }

    // Highlights: placed on this app's text of each book before the transaction.
    let v1_highlights = read_v1_highlights(&v1)?;
    let mut placed = Vec::new();
    let mut texts: HashMap<String, HashMap<(i64, String), String>> = HashMap::new();
    for h in v1_highlights {
        let Some(book) = imported.iter().find(|b| b.id == h.book_id) else {
            report.highlights_unplaced += 1;
            continue;
        };
        let blocks = texts
            .entry(book.id.clone())
            .or_insert_with(|| highlights::block_texts(&book.file_path));
        match blocks
            .get(&(h.chapter_index, h.block_id.clone()))
            .and_then(|t| highlights::place(t, &h).map(|r| (r, t[..].to_string())))
        {
            Some((range, block)) => placed.push((h.clone(), range.clone(), block[range].to_string())),
            None => report.highlights_unplaced += 1,
        }
    }

    store.transaction(|c| {
        for book in &imported {
            // Keep the later of the two "last opened" times.
            let app_opened: Option<i64> = c
                .query_row(
                    "SELECT last_opened_at FROM books WHERE id = ?1",
                    [&book.id],
                    |r| r.get(0),
                )
                .ok()
                .flatten();
            let mut book = book.clone();
            book.last_opened_at = book.last_opened_at.max(app_opened);
            library::upsert_book(c, &book)?;
            report.books += 1;
        }
        for (book_id, p) in &progress {
            if library::put_progress_if_newer(c, book_id, p)? {
                report.progress_updated += 1;
            }
        }
        for (book_id, at) in &finished {
            library::put_finished(c, book_id, *at)?;
            report.finished += 1;
        }
        for (key, value) in &settings {
            library::put_setting(c, key, value)?;
            report.settings += 1;
        }
        for &(table, columns, on_conflict) in READING_TABLES {
            let n = copy_rows(&v1, c, table, columns, on_conflict)?;
            report.reading.push((table, n));
        }
        import_study(&v1, c, &mut report)?;
        for (h, range, text) in &placed {
            // v1's id, so importing again adds nothing; a span this app already
            // highlighted is left as it is.
            let exists: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM highlights WHERE book_id = ?1 AND chapter_index = ?2
                   AND block_id = ?3 AND start_offset = ?4 AND end_offset = ?5)",
                rusqlite::params![h.book_id, h.chapter_index, h.block_id, range.start as i64, range.end as i64],
                |r| r.get(0),
            )?;
            if exists {
                continue;
            }
            report.highlights += c.execute(
                "INSERT OR IGNORE INTO highlights
                   (id, book_id, chapter_index, block_id, start_offset, end_offset, text, color, note, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                rusqlite::params![
                    h.id, h.book_id, h.chapter_index, h.block_id, range.start as i64, range.end as i64,
                    text, h.color, h.note, h.created_at, h.updated_at
                ],
            )?;
        }
        Ok(())
    })?;
    Ok(report)
}

fn read_v1_highlights(v1: &Connection) -> Result<Vec<highlights::V1Highlight>, ImportError> {
    if !table_exists(v1, "highlights")? {
        return Ok(Vec::new());
    }
    Ok(v1
        .prepare(
            "SELECT id, book_id, chapter_index, block_id, start_offset, end_offset, text, color, note, created_at, updated_at
             FROM highlights",
        )?
        .query_map([], |r| {
            Ok(highlights::V1Highlight {
                id: r.get(0)?,
                book_id: r.get(1)?,
                chapter_index: r.get(2)?,
                block_id: r.get(3)?,
                start: r.get::<_, i64>(4)?.max(0) as usize,
                end: r.get::<_, i64>(5)?.max(0) as usize,
                text: r.get(6)?,
                color: r.get(7)?,
                note: r.get(8)?,
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn table_exists(v1: &Connection, table: &str) -> Result<bool, bl_store::StoreError> {
    Ok(v1.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        [table],
        |r| r.get::<_, i64>(0),
    )? > 0)
}

/// M7 (`exercises.md` §4): concepts with their schedule, answers and
/// rules. Exercises are not copied; they are written again when each concept
/// comes due. v1's `detail` becomes `context` only when it names nobody and
/// is short; `produce` is asked as `recall`. A concept already in this app is
/// replaced only by a newer v1 row.
fn import_study(v1: &Connection, c: &Connection, report: &mut Report) -> Result<(), bl_store::StoreError> {
    if !table_exists(v1, "concepts")? {
        return Ok(());
    }
    let mut read = v1.prepare(
        "SELECT id, book_id, chapter_index, anchor_id, claim, detail, topic, source_quote, importance, tier, state, \
         streak, due_at, interval_days, ease, lapses, reps, suspended, created_at, updated_at \
         FROM concepts WHERE book_id IN (SELECT id FROM books)",
    )?;
    let app_books: std::collections::HashSet<String> = {
        let mut s = c.prepare("SELECT id FROM books")?;
        s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let mut write = c.prepare(
        "INSERT INTO concepts (id, book_id, chapter_index, unit_key, anchor_id, claim, context, topic, source_quote, importance, \
         tier, state, streak, due_at, interval_days, ease, lapses, reps, suspended, judged, created_at, updated_at) \
         VALUES (?1, ?2, ?3, '', ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, 0, ?19, ?20) \
         ON CONFLICT(id) DO UPDATE SET tier = excluded.tier, state = excluded.state, streak = excluded.streak, \
         due_at = excluded.due_at, interval_days = excluded.interval_days, ease = excluded.ease, lapses = excluded.lapses, \
         reps = excluded.reps, updated_at = excluded.updated_at WHERE excluded.updated_at > concepts.updated_at",
    )?;
    let mut rows = read.query([])?;
    while let Some(r) = rows.next()? {
        let book: String = r.get(1)?;
        if !app_books.contains(&book) {
            continue;
        }
        let detail: Option<String> = r.get(5)?;
        let context = detail.filter(|d| bl_core::checks::usable_context(d));
        let has_context = context.is_some();
        let tier = bl_core::srs::Tier::parse(&r.get::<_, String>(9)?).as_str();
        let changed = write.execute(rusqlite::params![
            r.get::<_, String>(0)?,
            book,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            context,
            r.get::<_, String>(6)?,
            r.get::<_, Option<String>>(7)?.unwrap_or_default(),
            r.get::<_, i64>(8)?,
            tier,
            r.get::<_, String>(10)?,
            r.get::<_, i64>(11)?,
            r.get::<_, i64>(12)?,
            r.get::<_, f64>(13)?,
            r.get::<_, f64>(14)?,
            r.get::<_, i64>(15)?,
            r.get::<_, i64>(16)?,
            r.get::<_, i64>(17)?,
            r.get::<_, i64>(18)?,
            r.get::<_, i64>(19)?
        ])?;
        report.concepts += changed;
        report.contexts_kept += (changed > 0 && has_context) as usize;
    }
    if table_exists(v1, "study_attempts")? {
        let mut read = v1.prepare(
            "SELECT id, subject_id, exercise_type, response, grade, model_grade, feedback, elapsed_ms, answered_at \
             FROM study_attempts WHERE subject_kind = 'concept'",
        )?;
        let mut write = c.prepare(
            "INSERT OR IGNORE INTO attempts (id, concept_id, kind, response, grade, model_grade, marking_json, elapsed_ms, answered_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        let mut rows = read.query([])?;
        while let Some(r) = rows.next()? {
            let values: Vec<rusqlite::types::Value> = (0..9).map(|i| r.get(i)).collect::<rusqlite::Result<_>>()?;
            report.attempts += write.execute(rusqlite::params_from_iter(values))?;
        }
    }
    if table_exists(v1, "study_rewards")? {
        let mut read = v1.prepare(
            "SELECT r.attempt_id, r.xp, r.multiplier, r.combo, r.critical, r.earned_at FROM study_rewards r \
             JOIN study_attempts a ON a.id = r.attempt_id WHERE a.subject_kind = 'concept'",
        )?;
        let mut write = c.prepare(
            "INSERT OR IGNORE INTO rewards (attempt_id, xp, multiplier, combo, critical, earned_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        let mut rows = read.query([])?;
        while let Some(r) = rows.next()? {
            let values: Vec<rusqlite::types::Value> = (0..6).map(|i| r.get(i)).collect::<rusqlite::Result<_>>()?;
            report.xp += write.execute(rusqlite::params_from_iter(values))?;
        }
    }
    if table_exists(v1, "generation_rules")? {
        let mut read = v1.prepare("SELECT id, book_id, rule, norm, hits, active, created_at, updated_at FROM generation_rules")?;
        let mut write = c.prepare(
            "INSERT INTO rules (id, book_id, text, norm, hits, active, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
             ON CONFLICT(id) DO UPDATE SET hits = excluded.hits, active = excluded.active, updated_at = excluded.updated_at \
             WHERE excluded.updated_at > rules.updated_at",
        )?;
        let mut rows = read.query([])?;
        while let Some(r) = rows.next()? {
            let values: Vec<rusqlite::types::Value> = (0..8).map(|i| r.get(i)).collect::<rusqlite::Result<_>>()?;
            report.rules += write.execute(rusqlite::params_from_iter(values))?;
        }
    }
    Ok(())
}

/// M5's tables: (name, columns, what to do when the row is already in this app).
const READING_TABLES: &[(&str, &str, &str)] = &[
    (
        "reading_sessions",
        "id, book_id, chapter_index, started_at, ended_at, active_ms, listened_ms, chars_seen, chars_new, blocks_seen, mode, page_turns, marks_made, tz_offset_min, finished",
        "REPLACE",
    ),
    (
        "sittings",
        "id, started_at, ended_at, active_ms, planned_ms, target_ms, extensions, rests, outcome, book_id, tz_offset_min",
        "REPLACE",
    ),
    ("reading_rests", "id, book_id, at, tz_offset_min, active_ms", "REPLACE"),
    (
        "reading_seen",
        "book_id, chapter_index, anchor_id, first_seen_at, last_seen_at, times",
        "MERGE_SEEN",
    ),
    ("chapter_read", "book_id, chapter_index, anchor_id, marked_at", "IGNORE"),
    (
        "skip_units",
        "book_id, chapter_index, anchor_id, start_anchor_id, end_anchor_id, chars, skipped_at",
        "IGNORE",
    ),
    // M6: generated indexes. v1 keeps rewriting them; its version wins.
    (
        "book_outline_meta",
        "book_id, generated_at, prompt_version, model",
        "REPLACE",
    ),
    (
        "book_outline",
        "book_id, ord, chapter_index, anchor_id, label, depth",
        "REPLACE",
    ),
];

/// Copies every row of `table` from v1 into this app (only rows whose book this app has,
/// for tables keyed on a book). A table v1 does not have is skipped.
fn copy_rows(
    v1: &Connection,
    app: &Connection,
    table: &str,
    columns: &str,
    on_conflict: &str,
) -> Result<usize, bl_store::StoreError> {
    let exists: bool = v1
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |r| r.get::<_, i64>(0),
        )
        .map(|n| n > 0)?;
    if !exists {
        return Ok(0);
    }
    let cols: Vec<&str> = columns.split(", ").collect();
    let placeholders: Vec<String> = (1..=cols.len()).map(|i| format!("?{i}")).collect();
    let insert = match on_conflict {
        "MERGE_SEEN" => format!(
            "INSERT INTO {table} ({columns}) VALUES ({}) ON CONFLICT(book_id, chapter_index, anchor_id) DO UPDATE SET
               first_seen_at = MIN(first_seen_at, excluded.first_seen_at),
               last_seen_at = MAX(last_seen_at, excluded.last_seen_at),
               times = MAX(times, excluded.times)",
            placeholders.join(", ")
        ),
        verb => format!("INSERT OR {verb} INTO {table} ({columns}) VALUES ({})", placeholders.join(", ")),
    };
    let book_filter = if cols.contains(&"book_id") && table != "sittings" && table != "reading_rests" {
        " WHERE book_id IN (SELECT id FROM books)"
    } else {
        ""
    };
    let mut read = v1.prepare(&format!("SELECT {columns} FROM {table}"))?;
    let mut write = app.prepare(&insert)?;
    // Rows whose book this app does not have would break the foreign key: skip them.
    let app_books: std::collections::HashSet<String> = {
        let mut s = app.prepare("SELECT id FROM books")?;
        s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?
    };
    let book_col = cols.iter().position(|c| *c == "book_id");
    let mut n = 0;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        let values: Vec<rusqlite::types::Value> =
            (0..cols.len()).map(|i| row.get(i)).collect::<rusqlite::Result<_>>()?;
        if !book_filter.is_empty()
            && let Some(i) = book_col
            && let rusqlite::types::Value::Text(b) = &values[i]
            && !app_books.contains(b)
        {
            continue;
        }
        write.execute(rusqlite::params_from_iter(values))?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A v1 library in a temporary folder: v1's own schema, two books (one
    /// with its file and cover, one whose file is gone), progress, a finished
    /// date and two settings.
    fn fake_v1(dir: &Path) {
        std::fs::create_dir_all(dir.join("books")).unwrap();
        std::fs::create_dir_all(dir.join("covers")).unwrap();
        std::fs::write(dir.join("books/a.epub"), b"epub-a").unwrap();
        std::fs::write(dir.join("covers/a.jpg"), b"jpg").unwrap();
        let c = Connection::open(dir.join("library.db")).unwrap();
        c.execute_batch(&format!(
            "CREATE TABLE books (id TEXT PRIMARY KEY, title TEXT NOT NULL, author TEXT NOT NULL DEFAULT '',
               language TEXT NOT NULL DEFAULT '', file_path TEXT NOT NULL, cover_path TEXT,
               added_at INTEGER NOT NULL, last_opened_at INTEGER, spine_count INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE progress (book_id TEXT PRIMARY KEY, chapter_index INTEGER NOT NULL DEFAULT 0,
               block_id TEXT, ratio REAL NOT NULL DEFAULT 0, updated_at INTEGER NOT NULL);
             CREATE TABLE book_finished (book_id TEXT PRIMARY KEY, finished_at INTEGER NOT NULL);
             CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE reading_sessions (id TEXT PRIMARY KEY, book_id TEXT NOT NULL, chapter_index INTEGER NOT NULL,
               started_at INTEGER NOT NULL, ended_at INTEGER NOT NULL, active_ms INTEGER NOT NULL, listened_ms INTEGER NOT NULL DEFAULT 0,
               chars_seen INTEGER NOT NULL DEFAULT 0, chars_new INTEGER NOT NULL DEFAULT 0, blocks_seen INTEGER NOT NULL DEFAULT 0,
               mode TEXT NOT NULL DEFAULT 'scroll', page_turns INTEGER NOT NULL DEFAULT 0, marks_made INTEGER NOT NULL DEFAULT 0,
               tz_offset_min INTEGER NOT NULL, finished INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE reading_seen (book_id TEXT NOT NULL, chapter_index INTEGER NOT NULL, anchor_id TEXT NOT NULL,
               first_seen_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL, times INTEGER NOT NULL DEFAULT 1,
               PRIMARY KEY (book_id, chapter_index, anchor_id));
             CREATE TABLE chapter_read (book_id TEXT NOT NULL, chapter_index INTEGER NOT NULL, anchor_id TEXT NOT NULL DEFAULT '',
               marked_at INTEGER NOT NULL, PRIMARY KEY (book_id, chapter_index, anchor_id));
             INSERT INTO reading_sessions VALUES ('s1', 'a', 2, 100, 200, 90, 90, 500, 400, 3, 'paged', 1, 0, -360, 0);
             INSERT INTO reading_sessions VALUES ('s2', 'zz', 2, 100, 200, 90, 90, 500, 400, 3, 'paged', 1, 0, -360, 0);
             INSERT INTO reading_seen VALUES ('a', 2, 'b0001', 50, 60, 2);
             INSERT INTO chapter_read VALUES ('a', 2, '', 70);
             INSERT INTO books VALUES ('a', 'Alfa', 'Ana', 'es', '{d}/books/a.epub', '{d}/covers/a.jpg', 10, 20, 5);
             INSERT INTO books VALUES ('b', 'Beta', '', '', '{d}/books/gone.epub', NULL, 11, NULL, 3);
             INSERT INTO progress VALUES ('a', 2, 'b0007', 0.5, 1000);
             INSERT INTO book_finished VALUES ('b', 777);
             INSERT INTO settings VALUES ('fontSize', '25'), ('theme', '\"dark\"');",
            d = dir.display()
        ))
        .unwrap();
    }

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("bl-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn imports_books_files_progress_finished_and_settings() {
        let (v1, dst) = (temp("v1-a"), temp("dst-a"));
        fake_v1(&v1);
        let mut store = Store::open(dst.join("library.db")).unwrap();
        let r = import_v1(&v1, &mut store, &dst).unwrap();
        assert_eq!(r.books, 2);
        assert_eq!(r.files_copied, 2, "epub and cover of 'a'");
        assert_eq!(r.missing_files, vec!["Beta".to_string()]);
        let lib = store.library().unwrap();
        let a = lib.iter().find(|e| e.book.id == "a").unwrap();
        assert!(a.book.file_path.starts_with(dst.to_str().unwrap()), "points at this app's copy");
        assert_eq!(std::fs::read(&a.book.file_path).unwrap(), b"epub-a");
        assert_eq!(a.book.author.as_deref(), Some("Ana"));
        assert_eq!(a.progress.as_ref().unwrap().block_id.as_deref(), Some("b0007"));
        let b = lib.iter().find(|e| e.book.id == "b").unwrap();
        assert_eq!(b.book.author, None, "v1's empty string becomes none");
        assert_eq!(b.finished_at, Some(777));
        assert_eq!(store.setting("theme").unwrap().as_deref(), Some("\"dark\""));
        let _ = (std::fs::remove_dir_all(&v1), std::fs::remove_dir_all(&dst));
    }

    #[test]
    fn running_twice_changes_nothing_and_copies_nothing() {
        let (v1, dst) = (temp("v1-b"), temp("dst-b"));
        fake_v1(&v1);
        let mut store = Store::open(dst.join("library.db")).unwrap();
        import_v1(&v1, &mut store, &dst).unwrap();
        let before = store.library().unwrap();
        let r = import_v1(&v1, &mut store, &dst).unwrap();
        assert_eq!(r.files_copied, 0);
        assert_eq!(r.progress_updated, 0);
        assert_eq!(store.library().unwrap(), before);
        let _ = (std::fs::remove_dir_all(&v1), std::fs::remove_dir_all(&dst));
    }

    #[test]
    fn reading_in_the_app_is_not_undone_by_a_later_import() {
        let (v1, dst) = (temp("v1-c"), temp("dst-c"));
        fake_v1(&v1);
        let mut store = Store::open(dst.join("library.db")).unwrap();
        import_v1(&v1, &mut store, &dst).unwrap();
        // The reader moves on in this app, later than v1's progress.
        store
            .set_progress(
                "a",
                &Progress {
                    chapter_index: 4,
                    block_id: Some("b0100".into()),
                    ratio: 0.1,
                    updated_at: 5000,
                },
            )
            .unwrap();
        store.touch_book("a", 6000).unwrap();
        import_v1(&v1, &mut store, &dst).unwrap();
        let a = store.library().unwrap().into_iter().find(|e| e.book.id == "a").unwrap();
        assert_eq!(a.progress.unwrap().chapter_index, 4);
        assert_eq!(a.book.last_opened_at, Some(6000));
        let _ = (std::fs::remove_dir_all(&v1), std::fs::remove_dir_all(&dst));
    }

    #[test]
    fn reading_rows_are_copied_and_seen_is_merged() {
        let (v1, dst) = (temp("v1-e"), temp("dst-e"));
        fake_v1(&v1);
        let mut store = Store::open(dst.join("library.db")).unwrap();
        // this app already saw b0001 later and more often.
        let r = import_v1(&v1, &mut store, &dst).unwrap();
        assert_eq!(
            r.reading,
            vec![
                ("reading_sessions", 1),
                ("sittings", 0),
                ("reading_rests", 0),
                ("reading_seen", 1),
                ("chapter_read", 1),
                ("skip_units", 0),
                ("book_outline_meta", 0),
                ("book_outline", 0)
            ],
            "the session of an unknown book (zz) is skipped; tables v1 lacks are 0"
        );
        store
            .conn()
            .execute("UPDATE reading_seen SET last_seen_at = 999, times = 5", [])
            .unwrap();
        import_v1(&v1, &mut store, &dst).unwrap();
        let (first, last, times): (i64, i64, i64) = store
            .conn()
            .query_row("SELECT first_seen_at, last_seen_at, times FROM reading_seen", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!((first, last, times), (50, 999, 5), "merging never loses this app's newer sightings");
        assert_eq!(store.session_rows().unwrap().len(), 1, "re-import does not duplicate");
        let _ = (std::fs::remove_dir_all(&v1), std::fs::remove_dir_all(&dst));
    }

    #[test]
    fn v1_is_never_written() {
        let (v1, dst) = (temp("v1-d"), temp("dst-d"));
        fake_v1(&v1);
        let before = std::fs::read(v1.join("library.db")).unwrap();
        let mut store = Store::open(dst.join("library.db")).unwrap();
        import_v1(&v1, &mut store, &dst).unwrap();
        assert_eq!(std::fs::read(v1.join("library.db")).unwrap(), before);
        let _ = (std::fs::remove_dir_all(&v1), std::fs::remove_dir_all(&dst));
    }
}
