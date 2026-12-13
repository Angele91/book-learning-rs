//! Rewrites the stored ideas in plain language (`bl_ai::plain`), the level
//! the reader picked on 2026-12-10. Run once, by hand; it can be run again
//! and only picks up what is not done (an idea is done once it has a
//! plain-language exercise, prompt version 3 or later).
//!
//! `plain_rewrite <db> <log.jsonl> --dry` rewrites two small batches and
//! prints them, storing nothing. `--run` rewrites everything, four calls at
//! a time, each batch stored in one transaction; every change is appended
//! to the log, old and new, so it can be read or undone.
use std::collections::BTreeMap;
use std::io::Write;
use std::sync::mpsc;

use bl_ai::plain::Texts;
use rusqlite::{Connection, params};

const BATCH: usize = 20;
const WORKERS: usize = 4;
/// `bl_ai::study::PROMPT_VERSION` when plain language came in.
const PLAIN_VERSION: i64 = 3;

struct Idea {
    id: String,
    book: String,
    language: String,
    texts: Texts,
}

fn load(conn: &Connection) -> Vec<Idea> {
    let mut stmt = conn
        .prepare(
            "SELECT c.id, b.title, coalesce(b.language, ''), c.claim, c.topic, c.context,
                    (SELECT prompt FROM exercises WHERE concept_id = c.id AND kind = 'tf' AND rejected_at IS NULL ORDER BY created_at DESC LIMIT 1),
                    (SELECT prompt FROM exercises WHERE concept_id = c.id AND kind = 'recall' AND rejected_at IS NULL ORDER BY created_at DESC LIMIT 1)
             FROM concepts c JOIN books b ON b.id = c.book_id
             WHERE c.suspended = 0
               AND NOT EXISTS (SELECT 1 FROM exercises e WHERE e.concept_id = c.id AND e.prompt_version >= ?1)
             ORDER BY b.title, c.chapter_index, c.anchor_id",
        )
        .unwrap();
    stmt.query_map([PLAIN_VERSION], |r| {
        Ok(Idea {
            id: r.get(0)?,
            book: r.get(1)?,
            language: r.get(2)?,
            texts: Texts {
                claim: r.get(3)?,
                topic: r.get(4)?,
                context: r.get::<_, Option<String>>(5)?.filter(|c| !c.trim().is_empty()),
                false_statement: r.get(6)?,
                question: r.get(7)?,
            },
        })
    })
    .unwrap()
    .map(|r| r.unwrap())
    .collect()
}

fn batches(ideas: Vec<Idea>, size: usize) -> Vec<Vec<Idea>> {
    let mut by_book: BTreeMap<String, Vec<Idea>> = BTreeMap::new();
    for i in ideas {
        by_book.entry(i.book.clone()).or_default().push(i);
    }
    let mut out = Vec::new();
    for (_, mut list) in by_book {
        while !list.is_empty() {
            let rest = list.split_off(list.len().min(size));
            out.push(std::mem::replace(&mut list, rest));
        }
    }
    out
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

/// Stores one batch: the idea's texts in place, the new false statement and
/// question as exercises of their own (the old ones stay, unused).
fn store(conn: &mut Connection, batch: &[Idea], got: &[Option<Texts>], log: &mut std::fs::File) -> (usize, usize) {
    let tx = conn.transaction().unwrap();
    let at = now();
    let (mut done, mut kept) = (0, 0);
    for (idea, new) in batch.iter().zip(got) {
        let Some(new) = new else {
            kept += 1;
            continue;
        };
        tx.execute(
            "UPDATE concepts SET claim = ?2, topic = ?3, context = ?4, updated_at = ?5 WHERE id = ?1",
            params![idea.id, new.claim, new.topic, new.context, at],
        )
        .unwrap();
        for (kind, text) in [("tf", &new.false_statement), ("recall", &new.question)] {
            if let Some(p) = text {
                tx.execute(
                    "INSERT INTO exercises (id, concept_id, kind, prompt, prompt_version, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![bl_store::reading::new_id(), idea.id, kind, p, PLAIN_VERSION, at],
                )
                .unwrap();
            }
        }
        let line = serde_json::json!({
            "id": idea.id, "book": idea.book,
            "old": { "claim": idea.texts.claim, "topic": idea.texts.topic, "context": idea.texts.context,
                     "false": idea.texts.false_statement, "question": idea.texts.question },
            "new": { "claim": new.claim, "topic": new.topic, "context": new.context,
                     "false": new.false_statement, "question": new.question },
        });
        writeln!(log, "{line}").unwrap();
        done += 1;
    }
    tx.commit().unwrap();
    (done, kept)
}

fn print(batch: &[Idea], got: &[Option<Texts>]) {
    for (idea, new) in batch.iter().zip(got) {
        println!("\n[{}]", idea.book);
        println!("  ANTES  {}", idea.texts.claim);
        match new {
            None => println!("  (se queda igual: no pasó los filtros)"),
            Some(n) => {
                println!("  AHORA  {}", n.claim);
                println!("  tema   {} → {}", idea.texts.topic, n.topic);
                if let Some(f) = &idea.texts.false_statement {
                    println!("  falsa  {f}\n      →  {}", n.false_statement.as_deref().unwrap_or("(se queda la de antes)"));
                }
                println!("  pregunta {} → {}", idea.texts.question.as_deref().unwrap_or("—"), n.question.as_deref().unwrap_or("(ninguna)"));
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (db, log_path, mode) = (&args[1], &args[2], args.get(3).map(String::as_str).unwrap_or("--dry"));
    let mut conn = Connection::open(db).unwrap();
    conn.busy_timeout(std::time::Duration::from_secs(30)).unwrap();
    let model = conn
        .query_row("SELECT value FROM settings WHERE key = 'anthropicModel'", [], |r| r.get::<_, String>(0))
        .ok()
        .map(|m| m.trim_matches('"').to_string());
    let ideas = load(&conn);
    eprintln!("{} ideas to rewrite", ideas.len());
    let mut all = batches(ideas, BATCH);
    if mode == "--dry" {
        // Ten ideas of a book with stored exercises, and ten of the last
        // book: a look before spending on the rest.
        let first = all.iter().position(|b| b.iter().any(|i| i.texts.false_statement.is_some())).unwrap_or(0);
        let last = all.len() - 1;
        let claude = bl_ai::Claude::from_keychain(model);
        for k in [first, last] {
            let b: Vec<Idea> = std::mem::take(&mut all[k]).into_iter().take(10).collect();
            let lang = b[0].language.clone();
            let texts: Vec<Texts> = b.iter().map(|i| i.texts.clone()).collect();
            match bl_ai::plain::rewrite(&claude, &texts, &lang) {
                Ok(got) => print(&b, &got),
                Err(e) => println!("failed: {e}"),
            }
        }
        return;
    }
    assert_eq!(mode, "--run", "--dry or --run");
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(log_path).unwrap();
    let total = all.len();
    let (job_tx, job_rx) = mpsc::channel::<Vec<Idea>>();
    let job_rx = std::sync::Arc::new(std::sync::Mutex::new(job_rx));
    let (done_tx, done_rx) = mpsc::channel::<(Vec<Idea>, Result<Vec<Option<Texts>>, String>)>();
    for _ in 0..WORKERS {
        let (rx, tx, model) = (job_rx.clone(), done_tx.clone(), model.clone());
        std::thread::spawn(move || {
            let claude = bl_ai::Claude::from_keychain(model);
            loop {
                let Ok(b) = rx.lock().unwrap().recv() else { break };
                let lang = b[0].language.clone();
                let texts: Vec<Texts> = b.iter().map(|i| i.texts.clone()).collect();
                let got = bl_ai::plain::rewrite(&claude, &texts, &lang).map_err(|e| e.to_string());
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
    let (mut done, mut kept, mut failed, mut n) = (0, 0, 0, 0);
    let t = std::time::Instant::now();
    for (b, got) in done_rx {
        n += 1;
        match got {
            Ok(got) => {
                let (d, k) = store(&mut conn, &b, &got, &mut log);
                done += d;
                kept += k;
            }
            Err(e) => {
                failed += b.len();
                eprintln!("  batch of {} from {} failed: {e}", b.len(), b[0].book);
            }
        }
        eprintln!("{n}/{total} batches · {done} rewritten · {kept} kept · {failed} failed · {:?}", t.elapsed());
    }
    eprintln!("done: {done} rewritten, {kept} kept as they were, {failed} in failed batches (run again to retry them)");
}
