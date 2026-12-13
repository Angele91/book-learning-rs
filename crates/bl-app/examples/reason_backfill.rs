//! Writes the reason ("Por qué") for stored ideas that have none
//! (`bl_ai::reasons`), from the book paragraph each idea comes from. Run by
//! hand; run again, it picks up only ideas with no reason row (an idea whose
//! passage gave none is stored with an empty one, and not asked again).
//!
//! `reason_backfill <db> --dry` writes ten and prints them, storing
//! nothing. `--run` does every idea, four calls at a time.
//! `--chapter-dry` / `--chapter-run`: for ideas whose paragraph gave no
//! reason, look in their whole chapter (one call per chapter).
//! `--why-none` lists how long the passage of each of those was.
use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc;

use bl_ai::reasons::Item;
use rusqlite::params;

const BATCH: usize = 20;
const WORKERS: usize = 4;
/// Words of book text given around an idea's paragraph.
const PASSAGE_WORDS: usize = 260;

struct Idea {
    id: String,
    book: String,
    language: String,
    item: Item,
}

/// The idea's paragraph with the ones on each side, trimmed around it.
fn passage(blocks: &[bl_epub::Block], anchor: &str, quote: &str) -> String {
    let Some(at) = blocks.iter().position(|b| b.anchor_id == anchor) else { return quote.to_string() };
    let own: Vec<&str> = blocks[at].text.split_whitespace().collect();
    let room = PASSAGE_WORDS.saturating_sub(own.len()) / 2;
    let before: Vec<&str> = blocks[..at].iter().rev().take(2).rev().flat_map(|b| b.text.split_whitespace()).collect();
    let after: Vec<&str> = blocks[at + 1..].iter().take(2).flat_map(|b| b.text.split_whitespace()).collect();
    let before = &before[before.len().saturating_sub(room)..];
    let after = &after[..after.len().min(room)];
    [before.join(" "), own.join(" "), after.join(" ")].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ")
}

fn load(conn: &rusqlite::Connection) -> Vec<Idea> {
    load_where(conn, "NOT EXISTS (SELECT 1 FROM concept_reasons r WHERE r.concept_id = c.id)")
}

fn load_where(conn: &rusqlite::Connection, filter: &str) -> Vec<Idea> {
    let rows: Vec<(String, String, String, String, i64, String, String, String)> = conn
        .prepare(&format!(
            "SELECT c.id, b.title, coalesce(b.language, ''), b.file_path, c.chapter_index, c.anchor_id, c.claim, c.source_quote
             FROM concepts c JOIN books b ON b.id = c.book_id
             WHERE c.suspended = 0 AND {filter}
             ORDER BY b.title, c.chapter_index, c.anchor_id"
        ))
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut chapters: HashMap<(String, i64), Vec<bl_epub::Block>> = HashMap::new();
    rows.into_iter()
        .map(|(id, book, language, path, chapter, anchor, claim, quote)| {
            let blocks = chapters.entry((path.clone(), chapter)).or_insert_with(|| {
                bl_epub::Epub::open(&path)
                    .ok()
                    .and_then(|e| e.chapter(chapter as usize).ok())
                    .map(|ch| bl_epub::blocks(&ch.body))
                    .unwrap_or_default()
            });
            Idea { id, book, language, item: Item { claim, passage: passage(blocks, &anchor, &quote) } }
        })
        .collect()
}

fn batches(ideas: Vec<Idea>) -> Vec<Vec<Idea>> {
    let mut by_book: BTreeMap<String, Vec<Idea>> = BTreeMap::new();
    for i in ideas {
        by_book.entry(i.book.clone()).or_default().push(i);
    }
    let mut out = Vec::new();
    for (_, mut list) in by_book {
        while !list.is_empty() {
            let rest = list.split_off(list.len().min(BATCH));
            out.push(std::mem::replace(&mut list, rest));
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (db, mode) = (&args[1], args.get(2).map(String::as_str).unwrap_or("--dry"));
    // Opening through the store brings the database up to the reasons table.
    let store = bl_store::Store::open(db).unwrap();
    let conn = store.conn();
    conn.busy_timeout(std::time::Duration::from_secs(30)).unwrap();
    let model = store.setting("anthropicModel").ok().flatten().map(|m| m.trim_matches('"').to_string());
    if mode == "--why-none" {
        // Diagnosis: the passage each idea left without a reason was given.
        let ideas: Vec<Idea> = load_where(conn, "EXISTS (SELECT 1 FROM concept_reasons r WHERE r.concept_id = c.id AND r.reason = '')");
        let mut found = 0;
        for i in &ideas {
            let w = i.item.passage.split_whitespace().count();
            found += (w > 60) as usize;
            println!("{w:>4} words · {}", i.item.claim.chars().take(70).collect::<String>());
        }
        println!("{} of {} with a passage of more than 60 words", found, ideas.len());
        return;
    }
    if mode.starts_with("--chapter") {
        return by_chapter(conn, model, mode == "--chapter-run");
    }
    let ideas = load(conn);
    eprintln!("{} ideas without a reason", ideas.len());
    let mut all = batches(ideas);
    if mode == "--dry" {
        let claude = bl_ai::Claude::from_keychain(model);
        let last = all.len() - 1;
        for k in [0, last] {
            let b: Vec<Idea> = std::mem::take(&mut all[k]).into_iter().take(5).collect();
            let items: Vec<Item> = b.iter().map(|i| i.item.clone()).collect();
            match bl_ai::reasons::write(&claude, &items, &b[0].language) {
                Ok(got) => {
                    for (i, w) in b.iter().zip(got) {
                        println!("\n[{}]\n  IDEA     {}\n  POR QUÉ  {}", i.book, i.item.claim, match w.as_deref() {
                            None => "(sin respuesta)",
                            Some("") => "(el pasaje no da razón)",
                            Some(w) => w,
                        });
                    }
                }
                Err(e) => println!("failed: {e}"),
            }
        }
        return;
    }
    assert_eq!(mode, "--run", "--dry or --run");
    let total = all.len();
    let (job_tx, job_rx) = mpsc::channel::<Vec<Idea>>();
    let job_rx = std::sync::Arc::new(std::sync::Mutex::new(job_rx));
    let (done_tx, done_rx) = mpsc::channel::<(Vec<Idea>, Result<Vec<Option<String>>, String>)>();
    for _ in 0..WORKERS {
        let (rx, tx, model) = (job_rx.clone(), done_tx.clone(), model.clone());
        std::thread::spawn(move || {
            let claude = bl_ai::Claude::from_keychain(model);
            loop {
                let Ok(b) = rx.lock().unwrap().recv() else { break };
                let items: Vec<Item> = b.iter().map(|i| i.item.clone()).collect();
                let got = bl_ai::reasons::write(&claude, &items, &b[0].language).map_err(|e| e.to_string());
                if tx.send((b, got)).is_err() {
                    break;
                }
            }
        });
    }
    drop(done_tx);
    for b in all.drain(..) {
        job_tx.send(b).unwrap();
    }
    drop(job_tx);
    let (mut with, mut without, mut failed, mut n) = (0, 0, 0, 0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    for (b, got) in done_rx {
        n += 1;
        match got {
            Ok(got) => {
                for (idea, w) in b.iter().zip(got) {
                    let Some(w) = w else { continue };
                    conn.execute(
                        "INSERT OR IGNORE INTO concept_reasons (concept_id, reason, prompt_version, created_at) VALUES (?1, ?2, ?3, ?4)",
                        params![idea.id, w, bl_ai::study::PROMPT_VERSION, now],
                    )
                    .unwrap();
                    if w.is_empty() { without += 1 } else { with += 1 }
                }
            }
            Err(e) => {
                failed += b.len();
                eprintln!("  batch of {} from {} failed: {e}", b.len(), b[0].book);
            }
        }
        eprintln!("{n}/{total} batches · {with} with a reason · {without} without · {failed} failed");
    }
    eprintln!("done: {with} with a reason, {without} whose passage gave none, {failed} in failed batches (run again to retry)");
}

/// Words of a chapter sent at most; a longer one is cut around its ideas.
const CHAPTER_WORDS: usize = 14_000;

fn by_chapter(conn: &rusqlite::Connection, model: Option<String>, store: bool) {
    let rows: Vec<(String, String, String, String, i64, String, String)> = conn
        .prepare(
            "SELECT c.id, b.title, coalesce(b.language, ''), b.file_path, c.chapter_index, c.anchor_id, c.claim
             FROM concepts c JOIN books b ON b.id = c.book_id JOIN concept_reasons r ON r.concept_id = c.id
             WHERE c.suspended = 0 AND r.reason = '' ORDER BY b.title, c.chapter_index, c.anchor_id",
        )
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let mut chapters: BTreeMap<(String, String, i64), Vec<(String, String, String, String)>> = BTreeMap::new();
    for (id, book, lang, path, ch, anchor, claim) in rows {
        chapters.entry((book, path, ch)).or_default().push((id, lang, anchor, claim));
    }
    eprintln!("{} chapters", chapters.len());
    let jobs: Vec<_> = if store { chapters.into_iter().collect() } else { chapters.into_iter().take(2).collect() };
    let (tx, rx) = mpsc::channel();
    let queue = std::sync::Arc::new(std::sync::Mutex::new(jobs));
    for _ in 0..WORKERS {
        let (queue, tx, model) = (queue.clone(), tx.clone(), model.clone());
        std::thread::spawn(move || {
            let claude = bl_ai::Claude::from_keychain(model);
            loop {
                let Some(((book, path, ch), ideas)) = queue.lock().unwrap().pop() else { break };
                let blocks = bl_epub::Epub::open(&path)
                    .ok()
                    .and_then(|e| e.chapter(ch as usize).ok())
                    .map(|c| bl_epub::blocks(&c.body))
                    .unwrap_or_default();
                let words: Vec<&str> = blocks.iter().flat_map(|b| b.text.split_whitespace()).collect();
                let text = if words.len() <= CHAPTER_WORDS {
                    blocks.iter().map(|b| b.text.as_str()).filter(|t| !t.trim().is_empty()).collect::<Vec<_>>().join("\n")
                } else {
                    // Around the first of its ideas.
                    let first = blocks.iter().position(|b| b.anchor_id == ideas[0].2).unwrap_or(0);
                    let start: usize = blocks[..first].iter().map(|b| b.text.split_whitespace().count()).sum::<usize>().saturating_sub(CHAPTER_WORDS / 3);
                    let start = start.min(words.len() - CHAPTER_WORDS);
                    words[start..start + CHAPTER_WORDS].join(" ")
                };
                let claims: Vec<String> = ideas.iter().map(|i| i.3.clone()).collect();
                let got = bl_ai::reasons::write_from_chapter(&claude, &text, &claims, &ideas[0].1).map_err(|e| e.to_string());
                if tx.send((book, ch, ideas, got)).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let (mut found, mut none, mut failed) = (0, 0, 0);
    for (book, ch, ideas, got) in rx {
        match got {
            Ok(got) => {
                for (idea, w) in ideas.iter().zip(got) {
                    let w = w.unwrap_or_default();
                    if store && !w.is_empty() {
                        conn.execute("UPDATE concept_reasons SET reason = ?2 WHERE concept_id = ?1 AND reason = ''", params![idea.0, w])
                            .unwrap();
                    }
                    if w.is_empty() { none += 1 } else { found += 1 }
                    if !store {
                        println!("\n[{book} · cap. {ch}]\n  IDEA     {}\n  POR QUÉ  {}", idea.3, if w.is_empty() { "(el capítulo tampoco da razón)" } else { &w });
                    }
                }
            }
            Err(e) => {
                failed += ideas.len();
                eprintln!("  {book} ch{ch} failed: {e}");
            }
        }
        eprintln!("{found} found · {none} still none · {failed} failed");
    }
}
