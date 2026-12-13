//! Entities for one real book, into a copy of the library (the real one is
//! not touched): `cargo run --release -p bl-entities --example entities_probe -- <title prefix>`.
//! Prints time per chapter and the shown entities per label, then the hidden ones by rule.

use bl_entities::{LABELS, MIN_MENTIONS, detect::Detector, group, model};

fn main() {
    let prefix = std::env::args().nth(1).unwrap_or_else(|| "El Arte de la Seducción".into());
    let home = std::env::var("HOME").unwrap();
    // The app moves the old folder on its next start; until then it is still there.
    let support = std::path::PathBuf::from(format!("{home}/Library/Application Support"));
    let data = ["book-learning-rs", "book-learning-v2"].iter().map(|d| support.join(d)).find(|d| d.exists()).expect("data folder");
    let copy = std::env::temp_dir().join("bl-entities-probe.db");
    let src = rusqlite_copy(&data.join("library.db"), &copy);
    let mut store = bl_store::Store::open(&src).unwrap();
    let book = store.library().unwrap().into_iter().find(|e| e.book.title.starts_with(&prefix)).expect("book").book;
    let dir = model::dir(&data);
    assert!(model::files_ready(&dir), "model missing in {}", dir.display());
    let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1));
    let detector = Detector::load(&dir, threads).unwrap();
    let t = std::time::Instant::now();
    let now = || 0;
    let stored = bl_entities::process_book(&mut store, &detector, &book.id, &book.file_path, LABELS, now, |d, n| {
        eprintln!("  chapter {d}/{n} at {:?}", t.elapsed())
    })
    .unwrap();
    println!("{}: {stored} mentions in {:?} ({threads} threads)", book.title, t.elapsed());
    let mentions = store.entity_mentions(&book.id).unwrap();
    let entities = group::group(&mentions, LABELS, MIN_MENTIONS);
    for l in LABELS {
        let shown: Vec<_> = entities.iter().filter(|e| e.label == l.key && e.hidden.is_none()).collect();
        println!("\n## {} — {} shown", l.key, shown.len());
        for e in shown.iter().take(20) {
            println!("  {:>4}x {:.2}  {}  {:?}", e.mentions.len(), e.mean_probability, e.name, &e.aliases[..e.aliases.len().min(3)]);
        }
    }
    let hidden = |f: fn(&group::Hidden) -> bool| entities.iter().filter(|e| e.hidden.as_ref().is_some_and(f)).count();
    println!(
        "\nhidden: {} not a name, {} low confidence, {} few mentions",
        hidden(|h| matches!(h, group::Hidden::NotAName)),
        hidden(|h| matches!(h, group::Hidden::LowConfidence { .. })),
        hidden(|h| matches!(h, group::Hidden::FewMentions { .. })),
    );
}

/// A consistent copy of the live database (WAL included) via VACUUM INTO.
fn rusqlite_copy(real: &std::path::Path, copy: &std::path::Path) -> std::path::PathBuf {
    let _ = std::fs::remove_file(copy);
    // Read-only: opening it through Store would migrate the real library.
    let s = rusqlite::Connection::open_with_flags(real, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    s.execute("VACUUM INTO ?1", [copy.to_str().unwrap()]).unwrap();
    copy.to_path_buf()
}
