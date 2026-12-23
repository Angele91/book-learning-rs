//! `bl-app add <file.epub>...`: copies each EPUB into the data folder's
//! `books/` (and its cover into `covers/`) and puts it in the library.
//!
//! The id comes from the file's bytes, so adding the same file again updates
//! the entry in place and keeps when it was added and last opened.

use std::path::Path;

use bl_store::{
    Store,
    library::{self, Book},
};

/// Adds one EPUB. Returns the stored book.
pub fn add(store: &Store, data: &Path, src: &Path, now_ms: i64) -> Result<Book, String> {
    let bytes = std::fs::read(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    let epub = bl_epub::Epub::from_bytes(bytes.clone())
        .map_err(|e| format!("{} is not a readable EPUB: {e}", src.display()))?;
    let id = format!("epub-{:016x}", fnv1a(&bytes));

    let books = data.join("books");
    std::fs::create_dir_all(&books).map_err(|e| e.to_string())?;
    let file = books.join(format!("{id}.epub"));
    std::fs::write(&file, &bytes).map_err(|e| format!("cannot write {}: {e}", file.display()))?;

    let cover_path = epub.cover_href.as_deref().and_then(|href| {
        let image = epub.bytes(href).ok()?;
        let ext = Path::new(href)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("img");
        let covers = data.join("covers");
        std::fs::create_dir_all(&covers).ok()?;
        let dst = covers.join(format!("{id}.{}", ext.to_lowercase()));
        std::fs::write(&dst, image).ok()?;
        Some(dst.display().to_string())
    });

    let known = store.book(&id).map_err(|e| e.to_string())?;
    let non_empty = |s: &str| {
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    };
    let fallback_title = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| id.clone());
    let book = Book {
        id: id.clone(),
        title: non_empty(&epub.meta.title).unwrap_or(fallback_title),
        author: non_empty(&epub.meta.author),
        language: non_empty(&epub.meta.language),
        file_path: file.display().to_string(),
        cover_path,
        added_at: known.as_ref().map_or(now_ms, |b| b.added_at),
        last_opened_at: known.and_then(|b| b.last_opened_at),
        spine_count: epub.spine.len() as i64,
    };
    library::upsert_book(store.conn(), &book).map_err(|e| e.to_string())?;
    index(store, &id, &epub).map_err(|e| e.to_string())?;
    Ok(book)
}

/// Puts every block of the book in the search index.
pub fn index(store: &Store, book_id: &str, epub: &bl_epub::Epub) -> bl_store::Result<()> {
    store.index_blocks(book_id, &blocks(epub))
}

/// What the index holds of a book: (chapter, anchor id, text), in reading order.
pub fn blocks(epub: &bl_epub::Epub) -> Vec<(i64, String, String)> {
    (0..epub.spine.len())
        .filter_map(|i| Some((i, epub.chapter(i).ok()?)))
        .flat_map(|(i, ch)| bl_epub::blocks(&ch.body).into_iter().map(move |b| (i as i64, b.anchor_id, b.text)))
        .collect()
}

/// The `add` command: every argument is a file. True when all were added.
pub fn run(store: &Store, data: &Path, files: &[String], now_ms: i64) -> bool {
    if files.is_empty() {
        eprintln!("usage: bl-app add <file.epub>...");
        return false;
    }
    let mut ok = true;
    for f in files {
        match add(store, data, Path::new(f), now_ms) {
            Ok(b) => eprintln!("added: {} ({} chapters)", b.title, b.spine_count),
            Err(e) => {
                eprintln!("{e}");
                ok = false;
            }
        }
    }
    ok
}

/// FNV-1a, 64 bits: a stable id for a file's bytes, with no dependency.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;
    use std::path::PathBuf;

    pub(crate) fn tiny_epub(title: &str) -> Vec<u8> {
        tiny_epub_with(title, "<p>Hello.</p>")
    }

    /// [`tiny_epub`] with `second` as the second chapter's body.
    pub(crate) fn tiny_epub_with(title: &str, second: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let mut put = |name: &str, body: &[u8]| {
            zip.start_file(name, opts).unwrap();
            zip.write_all(body).unwrap();
        };
        put("mimetype", b"application/epub+zip");
        put(
            "META-INF/container.xml",
            br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
        );
        let opf = format!(
            r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">x</dc:identifier><dc:title>{title}</dc:title><dc:creator>A. Writer</dc:creator><dc:language>en</dc:language></metadata><manifest><item id="c1" href="c1.xhtml" media-type="application/xhtml+xml"/><item id="c2" href="c2.xhtml" media-type="application/xhtml+xml"/><item id="cv" href="cover.png" media-type="image/png" properties="cover-image"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#
        );
        put("OEBPS/content.opf", opf.as_bytes());
        let page = br#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p>Hello.</p></body></html>"#;
        put("OEBPS/c1.xhtml", page);
        let page = format!(r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><body>{second}</body></html>"#);
        put("OEBPS/c2.xhtml", page.as_bytes());
        put("OEBPS/cover.png", b"not really a png");
        zip.finish().unwrap().into_inner()
    }

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("bl-add-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn adds_a_book_with_its_metadata_cover_and_copy() {
        let dir = temp("one");
        let src = dir.join("in.epub");
        std::fs::write(&src, tiny_epub("A Tiny Book")).unwrap();
        let data = dir.join("data");
        let store = Store::open_in_memory().unwrap();

        let b = add(&store, &data, &src, 1000).unwrap();
        assert_eq!(b.title, "A Tiny Book");
        assert_eq!(b.author.as_deref(), Some("A. Writer"));
        assert_eq!(b.language.as_deref(), Some("en"));
        assert_eq!(b.spine_count, 2);
        assert!(
            b.file_path
                .starts_with(data.join("books").to_str().unwrap())
        );
        assert_eq!(
            std::fs::read(&b.file_path).unwrap(),
            std::fs::read(&src).unwrap()
        );
        let cover = b.cover_path.clone().expect("a cover");
        assert_eq!(std::fs::read(cover).unwrap(), b"not really a png");
        let library = store.library().unwrap();
        assert_eq!(library.len(), 1);
        assert_eq!(library[0].book, b);
        assert_eq!(store.search_blocks("hello", Some(&b.id), 10).unwrap().len(), 2, "indexed for search");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adding_again_keeps_one_entry_and_its_dates() {
        let dir = temp("again");
        let src = dir.join("in.epub");
        std::fs::write(&src, tiny_epub("Twice")).unwrap();
        let data = dir.join("data");
        let store = Store::open_in_memory().unwrap();
        let first = add(&store, &data, &src, 1000).unwrap();
        store.touch_book(&first.id, 5000).unwrap();
        let second = add(&store, &data, &src, 9000).unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(second.added_at, 1000);
        assert_eq!(second.last_opened_at, Some(5000));
        assert_eq!(store.library().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_an_epub_is_refused_and_nothing_is_stored() {
        let dir = temp("bad");
        let src = dir.join("notes.epub");
        std::fs::write(&src, b"plain text").unwrap();
        let store = Store::open_in_memory().unwrap();
        assert!(add(&store, &dir.join("data"), &src, 1).is_err());
        assert!(!run(
            &store,
            &dir.join("data"),
            &[src.display().to_string()],
            1
        ));
        assert!(store.library().unwrap().is_empty());
        assert!(!dir.join("data/books").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
