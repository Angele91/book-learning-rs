//! Lays out every chapter of the real library (v1's books, read-only) and
//! checks what must hold whatever the fonts:
//!
//! - no line runs off its page;
//! - every line of every box is placed exactly once, in order;
//! - a box's lines cover its text from the first byte to the last;
//! - every v1 anchor that has visible text is drawn.
//!
//! Skipped when v1's library is not on this machine.

use std::time::{Duration, Instant};

use bl_epub::{
    Epub, blocks,
    css::{Cascade, Origin, ReaderVars},
};
use bl_layout::{Layouter, PageSize};
use rusqlite::{Connection, OpenFlags};

fn library() -> Option<Vec<String>> {
    let db = std::path::PathBuf::from(std::env::var("HOME").ok()?)
        .join("Library/Application Support/book-learning/library.db");
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let mut stmt = conn.prepare("SELECT file_path FROM books ORDER BY id").ok()?;
    let rows = stmt.query_map([], |r| r.get(0)).ok()?;
    Some(rows.map(|r| r.unwrap()).collect())
}

#[test]
fn every_chapter_lays_out_without_losing_text() {
    let Some(books) = library() else {
        eprintln!("v1 library not found; skipped");
        return;
    };
    let reader = ReaderVars::default();
    // v1's page: measure 37em at 25px, and a laptop-height column.
    let page = PageSize {
        width: 37.0 * reader.font_size,
        height: 1000.0,
    };
    let mut layouter = Layouter::new();
    let (mut chapters, mut pages, mut lines, mut hyphenated, mut sentences) = (0, 0, 0, 0, 0);
    let mut slowest = (Duration::ZERO, String::new());
    let mut problems: Vec<String> = Vec::new();
    let started = Instant::now();

    for path in books {
        let epub = Epub::open(&path).unwrap();
        layouter.set_language(Some(&epub.meta.language));
        let short = &path[path.len() - 13..path.len() - 5];
        for i in 0..epub.spine.len() {
            let ch = epub.chapter(i).unwrap();
            let mut cascade = Cascade::new(&reader);
            for s in epub.chapter_sheets(&ch) {
                cascade.add(&s, Origin::Book);
            }
            let styled = cascade.style(&ch.body);
            let t = Instant::now();
            let laid = layouter.layout(&styled, page, &|_| None);
            let took = t.elapsed();
            if took > slowest.0 {
                slowest = (took, format!("{short} ch{i}"));
            }
            chapters += 1;
            pages += laid.pages.len();

            // Lines fit their page.
            for (p, pg) in laid.pages.iter().enumerate() {
                for l in &pg.lines {
                    if l.top < -0.5 || l.top + l.height > page.height + 0.5 {
                        problems.push(format!("{short} ch{i} p{p}: line off page ({:.1}+{:.1})", l.top, l.height));
                    }
                }
            }
            // Every line placed once, in order, and lines cover their box's text.
            let placed: Vec<(usize, usize, std::ops::Range<usize>)> = laid
                .pages
                .iter()
                .flat_map(|p| p.lines.iter().map(|l| (l.block, l.line, l.text.clone())))
                .collect();
            lines += placed.len();
            hyphenated += laid
                .blocks
                .iter()
                .map(|b| (0..b.layout.len()).filter(|&l| b.line_ends_hyphenated(l)).count())
                .sum::<usize>();
            let expected: usize = laid.blocks.iter().map(|b| b.layout.len()).sum();
            if placed.len() != expected {
                problems.push(format!("{short} ch{i}: {} lines placed, {expected} laid out", placed.len()));
            }
            for w in placed.windows(2) {
                if (w[1].0, w[1].1) <= (w[0].0, w[0].1) {
                    problems.push(format!("{short} ch{i}: lines out of order"));
                    break;
                }
            }
            for (b, block) in laid.blocks.iter().enumerate() {
                let ranges: Vec<_> = placed.iter().filter(|p| p.0 == b).map(|p| p.2.clone()).collect();
                let covered = ranges.first().map(|r| r.start) == Some(0)
                    && ranges.last().map(|r| r.end) == Some(block.text.len())
                    && ranges.windows(2).all(|w| w[0].end == w[1].start);
                if !covered {
                    problems.push(format!("{short} ch{i} block {b}: lines do not cover the text"));
                }
            }
            // Every anchored box maps its bytes back onto its anchor's text.
            let anchor_text: std::collections::HashMap<String, String> = blocks(&ch.body)
                .into_iter()
                .map(|b| (b.anchor_id, b.text))
                .collect();
            for (b, block) in laid.blocks.iter().enumerate() {
                let Some(anchor) = &block.anchor else { continue };
                let source = &anchor_text[anchor];
                for (k, &(start, at)) in block.anchor_offsets.iter().enumerate() {
                    let end = block.anchor_offsets.get(k + 1).map_or(block.text.len(), |n| n.0);
                    let shown = block.text[start..end].trim_end_matches('\u{2028}');
                    // `text-transform` may change case, never length.
                    let same = source
                        .get(at..at + shown.len())
                        .is_some_and(|a| a.to_lowercase() == shown.to_lowercase())
                        && block.to_anchor(start) == at;
                    if !same {
                        problems.push(format!("{short} ch{i} block {b} ({anchor}): segment {k} does not map: shown {:?} / anchor {:?}", shown.chars().take(25).collect::<String>(), source.get(at..).unwrap_or("").chars().take(25).collect::<String>()));
                    }
                }
            }
            // Every sentence the voice will read can be lit on a page.
            for (el, blk) in bl_epub::anchors::blocks_with_elements(&ch.body) {
                let pre = el.local_name() == "pre";
                for u in bl_core::speech::utterances(&blk.text, pre) {
                    sentences += 1;
                    if laid.anchor_rects(&blk.anchor_id, &u.range).is_empty() {
                        problems.push(format!("{short} ch{i} {}: sentence without rectangles: {:?}", blk.anchor_id, u.text.chars().take(40).collect::<String>()));
                    }
                }
            }
            // Every anchor with visible text is drawn.
            for blk in blocks(&ch.body) {
                if blk.text.trim().is_empty() {
                    continue;
                }
                if laid.page_of_anchor(&blk.anchor_id).is_none() {
                    problems.push(format!("{short} ch{i}: anchor {} not drawn ({:?}…)", blk.anchor_id, blk.text.chars().take(30).collect::<String>()));
                }
            }
        }
    }
    eprintln!(
        "laid out {chapters} chapters, {pages} pages, {lines} lines ({hyphenated} hyphenated), {sentences} sentences located, in {:?}; slowest chapter {:?} ({}); {} problems",
        started.elapsed(),
        slowest.0,
        slowest.1,
        problems.len()
    );
    for p in problems.iter().take(25) {
        eprintln!("  {p}");
    }
    assert!(problems.is_empty());
}
