//! Golden test: the sentences this crate would send to the voice already have audio in
//! v1's cache, because this crate cuts and cleans them exactly as v1 did.
//!
//! For every chapter of every book: every leaf block's utterances → cache key
//! (Fish, v1's model and the voice for the book's language) → is the file in
//! v1's `tts/` folder? Chapters v1 read aloud should be (almost) all hits; a
//! miss in the middle of a fully-cached chapter is a sentence this crate cuts or cleans
//! differently. Read-only; skipped without v1.

use std::collections::HashMap;

use bl_core::speech::{fish_cache_key, utterances};
use bl_epub::{Epub, anchors::blocks_with_elements};
use rusqlite::{Connection, OpenFlags};

#[test]
fn v1_cached_chapters_are_fully_reproduced() {
    let Some(home) = std::env::var_os("HOME") else { return };
    let dir = std::path::PathBuf::from(home).join("Library/Application Support/book-learning");
    let Ok(conn) = Connection::open_with_flags(dir.join("library.db"), OpenFlags::SQLITE_OPEN_READ_ONLY) else {
        eprintln!("v1 not found; skipped");
        return;
    };
    let setting = |k: &str| -> Option<String> {
        conn.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get::<_, String>(0))
            .ok()
            .map(|v| v.trim_matches('"').to_string())
    };
    let model = setting("fishTtsModel").unwrap_or_else(|| "s2.1-pro-free".into());
    let voice_es = setting("fishVoiceEs").expect("fishVoiceEs");
    let voice_en = setting("fishVoiceEn").expect("fishVoiceEn");
    let cache: std::collections::HashSet<String> = std::fs::read_dir(dir.join("tts"))
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".wav").map(String::from))
        .collect();

    let books: Vec<(String, String)> = conn
        .prepare("SELECT title, file_path FROM books")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();

    let (mut total, mut hits) = (0usize, 0usize);
    let mut full_chapters = 0;
    // Misses inside chapters that are otherwise ≥ 90% cached: this crate disagrees with v1.
    let mut suspicious: Vec<String> = Vec::new();
    let mut per_book: HashMap<String, (usize, usize)> = HashMap::new();
    for (title, path) in books {
        let epub = Epub::open(&path).unwrap();
        let voice = if epub.meta.language.to_lowercase().starts_with("es") { &voice_es } else { &voice_en };
        for i in 0..epub.spine.len() {
            let ch = epub.chapter(i).unwrap();
            let mut said = Vec::new();
            for (el, block) in blocks_with_elements(&ch.body) {
                let pre = el.local_name().eq_ignore_ascii_case("pre");
                said.extend(utterances(&block.text, pre).into_iter().map(|u| u.text));
            }
            let found: Vec<bool> = said.iter().map(|t| cache.contains(&fish_cache_key(&model, voice, t))).collect();
            let n = found.len();
            let h = found.iter().filter(|&&f| f).count();
            total += n;
            hits += h;
            let e = per_book.entry(title.clone()).or_default();
            e.0 += n;
            e.1 += h;
            if n > 0 && h == n {
                full_chapters += 1;
            } else if n >= 10 && h * 10 >= n * 9 {
                for (t, f) in said.iter().zip(&found) {
                    if !f {
                        suspicious.push(format!("{title} ch{i}: {t:?}"));
                    }
                }
            }
        }
    }
    eprintln!("sentences: {total}, already in v1's cache: {hits} ({:.1}%); chapters fully cached: {full_chapters}", 100.0 * hits as f64 / total.max(1) as f64);
    let mut rows: Vec<_> = per_book.into_iter().collect();
    rows.sort();
    for (t, (n, h)) in rows {
        eprintln!("  {:5.1}%  {t}", 100.0 * h as f64 / n.max(1) as f64);
    }
    for s in &suspicious {
        eprintln!("  miss: {s}");
    }
    // Measured 2026-12-09 (after the pre-Unicode-15.1 `;` rule): 18,111 hits,
    // 87 whole chapters. The only misses inside otherwise-cached chapters are
    // the one-to-three-word entries of a contents page ("Cubierta", "Notas"),
    // which v1 never read aloud. Any other miss is this crate cutting or cleaning a
    // sentence differently from v1.
    assert!(hits >= 18_100, "only {hits} sentences matched v1's cache");
    assert!(full_chapters >= 87, "only {full_chapters} chapters fully cached");
    let real: Vec<_> = suspicious
        .iter()
        .filter(|s| s.rsplit(": ").next().is_some_and(|t| t.split_whitespace().count() > 3))
        .collect();
    assert!(real.is_empty(), "this crate cuts or cleans sentences differently: {real:#?}");
}
