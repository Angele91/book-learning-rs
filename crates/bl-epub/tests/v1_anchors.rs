//! Golden test: every anchor v1 ever stored must come out of this crate unchanged.
//!
//! Reads v1's `library.db` **read-only** and the EPUB files it points at, and
//! compares, chapter by chapter, `(anchor_id, path, text_hash, text_len)` with
//! what `bl_epub` computes. Skipped (with a note) when the database is absent,
//! so it runs only on the machine that has the real library.
//!
//! `BL_V1_DB` overrides the database path.

use std::collections::BTreeMap;

use bl_epub::{Epub, blocks};
use rusqlite::{Connection, OpenFlags};

type Row = (String, String, String, usize);

fn v1_db() -> Option<std::path::PathBuf> {
    // No HOME on Windows: there is no v1 there either.
    let path: std::path::PathBuf = std::env::var_os("BL_V1_DB").map(Into::into).or_else(|| {
        let home = std::path::PathBuf::from(std::env::var_os("HOME")?);
        Some(home.join("Library/Application Support/book-learning/library.db"))
    })?;
    path.exists().then_some(path)
}

#[test]
fn every_v1_anchor_is_reproduced() {
    let Some(db) = v1_db() else {
        eprintln!("v1 library.db not found; golden anchor test skipped");
        return;
    };
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();

    let books: BTreeMap<String, String> = conn
        .prepare("SELECT id, file_path FROM books")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();

    let mut expected: BTreeMap<(String, usize), Vec<Row>> = BTreeMap::new();
    let mut stmt = conn
        .prepare(
            "SELECT book_id, chapter_index, anchor_id, path, text_hash, text_len \
             FROM anchors ORDER BY book_id, chapter_index, anchor_id",
        )
        .unwrap();
    for row in stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? as usize,
                (
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)? as usize,
                ),
            ))
        })
        .unwrap()
    {
        let (book, chapter, data) = row.unwrap();
        expected.entry((book, chapter)).or_default().push(data);
    }

    let mut rows = 0;
    let mut matched_chapters = 0;
    let mut failures = Vec::new();
    let mut open: Option<(String, Epub)> = None;
    for ((book_id, index), want) in &expected {
        rows += want.len();
        if open.as_ref().is_none_or(|(id, _)| id != book_id) {
            let path = &books[book_id];
            open = Some((book_id.clone(), Epub::open(path).expect("open epub")));
        }
        let epub = &open.as_ref().unwrap().1;
        let got: Vec<Row> = match epub.chapter(*index) {
            Ok(ch) => blocks(&ch.body)
                .into_iter()
                .map(|b| {
                    let (hash, len) = (b.text_hash(), b.text_len());
                    (b.anchor_id, b.path, hash, len)
                })
                .collect(),
            Err(e) => {
                failures.push(format!("{book_id} ch{index}: {e}"));
                continue;
            }
        };
        if &got == want {
            matched_chapters += 1;
        } else {
            let first = want
                .iter()
                .zip(&got)
                .position(|(w, g)| w != g)
                .unwrap_or(want.len().min(got.len()));
            failures.push(format!(
                "{} ch{index}: v1 {} blocks, now {}; first difference at #{first}: v1 {:?} / now {:?}",
                &book_id[..8],
                want.len(),
                got.len(),
                want.get(first),
                got.get(first)
            ));
        }
    }

    eprintln!(
        "golden anchors: {rows} rows in {} chapters; {matched_chapters} chapters identical, {} differ",
        expected.len(),
        failures.len()
    );
    for f in failures.iter().take(20) {
        eprintln!("  {f}");
    }
    assert!(failures.is_empty(), "{} chapters differ from v1", failures.len());
}

#[test]
fn spine_length_matches_v1_for_every_book() {
    let Some(db) = v1_db() else { return };
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let mut stmt = conn
        .prepare("SELECT id, file_path, spine_count FROM books")
        .unwrap();
    let rows: Vec<(String, String, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(!rows.is_empty());
    for (id, path, spine_count) in rows {
        let epub = Epub::open(&path).unwrap();
        assert_eq!(epub.spine.len() as i64, spine_count, "book {id}");
        assert!(!epub.toc.is_empty(), "book {id} has a table of contents");
        assert!(epub.cover_href.is_some(), "book {id} has a cover");
        // Every chapter parses.
        for i in 0..epub.spine.len() {
            epub.chapter(i).unwrap_or_else(|e| panic!("book {id} ch{i}: {e}"));
        }
    }
}

/// Every chapter of every book styles without panicking, and quickly.
#[test]
fn every_chapter_of_the_library_styles() {
    use bl_epub::css::{Cascade, Origin, ReaderVars, StyledElement, StyledNode, style::Display};
    let Some(db) = v1_db() else { return };
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let paths: Vec<String> = conn
        .prepare("SELECT file_path FROM books")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();

    fn count(e: &StyledElement<'_>, blocks: &mut usize, hidden: &mut usize) {
        match e.style.display {
            Display::Block | Display::ListItem => *blocks += 1,
            Display::None => *hidden += 1,
            Display::Inline => {}
        }
        for c in &e.children {
            if let StyledNode::Element(c) = c {
                count(c, blocks, hidden);
            }
        }
    }

    let started = std::time::Instant::now();
    let (mut chapters, mut sheets, mut rules, mut blocks, mut hidden) = (0, 0, 0, 0, 0);
    let mut slowest = (std::time::Duration::ZERO, String::new());
    for path in paths {
        let epub = Epub::open(&path).unwrap();
        for i in 0..epub.spine.len() {
            let t = std::time::Instant::now();
            let ch = epub.chapter(i).unwrap();
            let book_sheets = epub.chapter_sheets(&ch);
            let mut cascade = Cascade::new(&ReaderVars::default());
            for s in &book_sheets {
                rules += s.rules.len();
                cascade.add(s, Origin::Book);
            }
            sheets += book_sheets.len();
            let styled = cascade.style(&ch.body);
            count(&styled, &mut blocks, &mut hidden);
            chapters += 1;
            let took = t.elapsed();
            if took > slowest.0 {
                slowest = (took, format!("{} ch{i}", &path[path.len() - 13..path.len() - 5]));
            }
        }
    }
    eprintln!(
        "styled {chapters} chapters in {:?} ({sheets} book sheets, {rules} rules, {blocks} block boxes, {hidden} hidden); slowest {:?} ({})",
        started.elapsed(),
        slowest.0,
        slowest.1
    );
    assert!(chapters > 300);
}

/// v1's generated indexes point at paragraphs this crate numbers identically, and the
/// verdict on each book's own contents is printed for the record.
#[test]
fn v1_generated_outlines_land_on_real_paragraphs() {
    use bl_epub::outline::{count_words, toc_quality};
    let Some(db) = v1_db() else { return };
    let conn = Connection::open_with_flags(&db, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let books: Vec<(String, String, String)> = conn
        .prepare("SELECT id, title, file_path FROM books ORDER BY title")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut missing = Vec::new();
    let mut checked = 0;
    for (id, title, path) in books {
        let epub = Epub::open(&path).unwrap();
        let words: usize = (0..epub.spine.len())
            .filter_map(|i| epub.chapter(i).ok())
            .map(|c| blocks(&c.body).iter().map(|b| count_words(&b.text)).sum::<usize>())
            .sum();
        let entries: Vec<(i64, String)> = conn
            .prepare("SELECT chapter_index, anchor_id FROM book_outline WHERE book_id = ?1")
            .unwrap()
            .query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        eprintln!(
            "{:?} own contents: {} entries, verdict {:?}; v1 generated {} entries",
            title.chars().take(30).collect::<String>(),
            epub.toc.len(),
            toc_quality(&epub.toc, epub.spine.len(), Some(words)),
            entries.len()
        );
        for (chapter, anchor) in entries {
            checked += 1;
            let ch = epub.chapter(chapter as usize).unwrap();
            if !blocks(&ch.body).iter().any(|b| b.anchor_id == anchor) {
                missing.push(format!("{title} ch{chapter} {anchor}"));
            }
        }
    }
    eprintln!("outline entries checked: {checked}, missing: {}", missing.len());
    assert!(checked > 500);
    assert!(missing.is_empty(), "{missing:?}");
}
