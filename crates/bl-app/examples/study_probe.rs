//! Writes and judges one real stretch, printing everything; stores nothing.
//! `study_probe <title prefix> <chapter>`
fn main() {
    let mut args = std::env::args().skip(1);
    let prefix = args.next().unwrap_or_else(|| "Por qué dormimos".into());
    let chapter: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(8);
    let home = std::env::var("HOME").unwrap();
    let db = format!("file:{home}/Library/Application Support/book-learning-rs/library.db?mode=ro");
    let conn = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI).unwrap();
    let (id, title, path, lang): (String, String, String, Option<String>) = conn
        .query_row("SELECT id, title, file_path, language FROM books WHERE title LIKE ?1 || '%'", [&prefix], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .unwrap();
    let starts: Vec<String> = conn
        .prepare("SELECT anchor_id FROM book_outline WHERE book_id = ?1 AND chapter_index = ?2 ORDER BY ord")
        .unwrap()
        .query_map(rusqlite::params![id, chapter as i64], |r| r.get(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    let epub = bl_epub::Epub::open(&path).unwrap();
    let ch = epub.chapter(chapter).unwrap();
    let blocks = bl_epub::blocks(&ch.body);
    let units = bl_epub::outline::split_units(&blocks, &starts);
    println!("{title} ch{chapter}: {} blocks, {} stretches", blocks.len(), units.len());
    let (key, range) = units
        .iter()
        .find(|(_, r)| blocks[r.clone()].iter().map(|b| b.text.split_whitespace().count()).sum::<usize>() >= 600)
        .cloned()
        .unwrap_or_else(|| units[0].clone());
    let unit = bl_ai::study::UnitText {
        book_title: title.clone(),
        language: lang.unwrap_or_default(),
        section_title: blocks[range.start].text.chars().take(80).collect(),
        blocks: blocks[range.clone()].iter().filter(|b| !b.text.trim().is_empty()).map(|b| (b.anchor_id.clone(), b.text.clone())).collect(),
    };
    println!("stretch {key:?}: {} words, budget {}", unit.words(), bl_ai::study::budget(unit.words()));
    let claude = bl_ai::Claude::from_keychain(Some("claude-sonnet-5-5".into()));
    let t = std::time::Instant::now();
    match bl_ai::study::write_unit(&claude, &unit, &[]) {
        Ok((written, refused)) => {
            println!("done in {:?}", t.elapsed());
            for w in &written {
                println!("\n* {}{}", w.claim, w.suspended.as_ref().map(|r| format!("  [SUSPENDED: {r}]")).unwrap_or_default());
                println!("  topic: {}", w.topic);
                if let Some(c) = &w.context { println!("  context: {c}"); }
                println!("  Q: {}", w.question.as_deref().unwrap_or("—"));
                println!("  F: {}", w.false_statement.as_deref().unwrap_or("—"));
            }
            println!("\nrefused:");
            for r in &refused {
                println!("  [{} {}] {} — {}", r.stage, r.kind, r.claim.chars().take(60).collect::<String>(), r.reason);
            }
        }
        Err(e) => println!("failed after {:?}: {e}", t.elapsed()),
    }
}
