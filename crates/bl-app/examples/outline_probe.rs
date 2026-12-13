//! A real generated index for one book, into a copy of the library (the real
//! one is not touched). `cargo run -p bl-app --example outline_probe -- <title prefix>`
fn main() {
    let prefix = std::env::args().nth(1).unwrap_or_else(|| "Los seis pilares".into());
    let home = std::env::var("HOME").unwrap();
    let real = format!("{home}/Library/Application Support/book-learning-rs/library.db");
    let copy = std::env::temp_dir().join("bl-outline-probe.db");
    let src = rusqlite::Connection::open_with_flags(&real, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let _ = std::fs::remove_file(&copy);
    src.execute("VACUUM INTO ?1", [copy.to_str().unwrap()]).unwrap();
    let store = bl_store::Store::open(&copy).unwrap();
    let book = store
        .library()
        .unwrap()
        .into_iter()
        .find(|e| e.book.title.starts_with(&prefix))
        .expect("book")
        .book;
    let epub = bl_epub::Epub::open(&book.file_path).unwrap();
    let probes = bl_epub::outline::probe_book(&epub);
    println!("{}: {} candidates in {} batches", book.title, probes.len(), probes.len().div_ceil(bl_ai::outline::BATCH));
    let t = std::time::Instant::now();
    let rx = bl_app_outline(copy.clone(), &book, &epub);
    for msg in rx {
        match msg {
            Msg::Progress(d, n) => println!("  batch {d}/{n} at {:?}", t.elapsed()),
            Msg::Done(r) => println!("done in {:?}: {r:?}", t.elapsed()),
        }
    }
    let rows = bl_store::Store::open(&copy).unwrap().outline(&book.id).unwrap();
    for r in rows.iter().take(25) {
        println!("  {}{} (ch{} {})", "  ".repeat(r.depth as usize), r.label, r.chapter_index, r.anchor_id);
    }
    println!("  … {} entries", rows.len());
}

enum Msg {
    Progress(usize, usize),
    Done(Result<usize, String>),
}

fn bl_app_outline(db: std::path::PathBuf, book: &bl_store::Book, epub: &bl_epub::Epub) -> std::sync::mpsc::Receiver<Msg> {
    // The same steps as the app's background generator.
    let (tx, rx) = std::sync::mpsc::channel();
    let probes = bl_epub::outline::probe_book(epub);
    let (title, lang, id) = (book.title.clone(), book.language.clone().unwrap_or_default(), book.id.clone());
    std::thread::spawn(move || {
        let claude = bl_ai::Claude::from_keychain(Some("claude-sonnet-5-5".into()));
        let r = bl_ai::outline::generate(&claude, &title, &lang, &probes, |d, n| {
            let _ = tx.send(Msg::Progress(d, n));
        });
        let r = r.map_err(|e| e.to_string()).and_then(|rows| {
            let entries: Vec<_> = rows
                .iter()
                .map(|r| bl_store::outline::OutlineEntry {
                    chapter_index: r.chapter_index as i64,
                    anchor_id: r.anchor_id.clone(),
                    label: r.label.clone(),
                    depth: r.depth,
                })
                .collect();
            let mut s = bl_store::Store::open(&db).map_err(|e| e.to_string())?;
            s.replace_outline(&id, &entries, 0, 2, "probe").map_err(|e| e.to_string())?;
            Ok(entries.len())
        });
        let _ = tx.send(Msg::Done(r));
    });
    rx
}
