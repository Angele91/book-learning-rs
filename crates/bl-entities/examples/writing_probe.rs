//! Haiku's part for one chapter of a real book, on a copy of the library
//! (the real one is not touched):
//! `cargo run -p bl-entities --example writing_probe -- <title prefix> <chapter>`.
//! Prints the techniques found with their quotes, then describes the ten
//! most mentioned entities shown.

use bl_ai::{Claude, entities::{MODEL, write_techniques}};
use bl_entities::writing;

fn main() {
    let mut args = std::env::args().skip(1);
    let prefix = args.next().unwrap_or_else(|| "El Arte de la Seducción".into());
    let chapter: usize = args.next().and_then(|c| c.parse().ok()).unwrap_or(10);
    let home = std::env::var("HOME").unwrap();
    let data = std::path::PathBuf::from(format!("{home}/Library/Application Support/book-learning-rs"));
    let copy = std::env::temp_dir().join("bl-writing-probe.db");
    let _ = std::fs::remove_file(&copy);
    {
        let src = rusqlite::Connection::open_with_flags(data.join("library.db"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        src.execute("VACUUM INTO ?1", [copy.to_str().unwrap()]).unwrap();
    }
    let store = bl_store::Store::open(&copy).unwrap();
    let book = store.library().unwrap().into_iter().find(|e| e.book.title.starts_with(&prefix)).expect("book").book;
    let claude = Claude::from_keychain(Some(MODEL.into()));

    let epub = bl_epub::Epub::open(&book.file_path).unwrap();
    let paras: Vec<(String, String)> = epub
        .chapter(chapter)
        .map(|c| bl_epub::anchors::blocks(&c.body).into_iter().map(|b| (b.anchor_id, b.text)).collect())
        .unwrap_or_default();
    let words: usize = paras.iter().map(|(_, t)| t.split_whitespace().count()).sum();
    let t = std::time::Instant::now();
    let techniques = write_techniques(&claude, &paras, &epub.meta.language).unwrap();
    println!("{} · chapter {chapter} ({words} words): {} techniques in {:?}", book.title, techniques.len(), t.elapsed());
    for tq in &techniques {
        println!("- {}", tq.name);
        for (anchor, r) in &tq.quotes {
            let text = &paras.iter().find(|(a, _)| a == anchor).unwrap().1[r.clone()];
            println!("    {anchor}: «{text}»");
        }
    }

    let (_, es, _) = writing::entities(&store, &book.id).unwrap();
    let keys: Vec<String> = es.iter().filter(|e| e.hidden.is_none()).take(10).map(|e| e.key.clone()).collect();
    let t = std::time::Instant::now();
    let n = writing::describe(&store, &claude, &book.id, &book.file_path, &keys, || 0).unwrap();
    println!("\n{n} descriptions in {:?}", t.elapsed());
    let d = store.entity_descriptions(&book.id).unwrap();
    for k in &keys {
        println!("- {k}: {}", d.get(k).map_or("—", String::as_str));
    }
    let _ = std::fs::remove_file(&copy);
}
