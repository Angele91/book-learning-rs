//! A book's highlights and notes to a Markdown file: `bl-app export <book>
//! [file.md]`, and `e` in the reader's highlights list.

use bl_core::export::{Quote, markdown};
use bl_layout::PageSize;
use bl_store::{Store, library::Book};

use crate::{book::OpenBook, reader::chapter_name, theme::look, toc};

/// The file name offered for a book's export: its title, without the
/// characters that macOS, Linux or Windows reject in a name.
pub fn file_name(title: &str) -> String {
    format!("{}.md", title.replace(['/', '\\', ':', '?', '*', '"', '<', '>', '|'], "-"))
}

/// The book's highlights as Markdown, with the pages `open` has at `size`.
pub fn document(store: &Store, book: &Book, open: &mut OpenBook, size: PageSize) -> bl_store::Result<String> {
    let names = toc::panel(store, &book.id, &open.epub).items;
    let quotes: Vec<Quote> = store
        .book_highlights(&book.id)?
        .into_iter()
        .map(|h| {
            let chapter = (h.chapter_index.max(0) as usize).min(open.chapters().saturating_sub(1));
            let h = h.highlight;
            let layout = open.layout(chapter, size);
            let page = layout
                .page_of_range(&h.block_id, &h.range)
                .or_else(|| layout.page_of_anchor(&h.block_id))
                .unwrap_or(0);
            Quote { chapter_name: chapter_name(&names, chapter), text: h.text, note: h.note, page: page + 1 }
        })
        .collect();
    Ok(markdown(&book.title, book.author.as_deref(), &quotes))
}

/// The one book `wanted` names: its id, else part of its title.
fn find(store: &Store, wanted: &str) -> Result<Book, String> {
    let books: Vec<Book> = store.library().map_err(|e| e.to_string())?.into_iter().map(|e| e.book).collect();
    if let Some(b) = books.iter().find(|b| b.id == wanted) {
        return Ok(b.clone());
    }
    let part = wanted.to_lowercase();
    let mut found: Vec<Book> = books.into_iter().filter(|b| b.title.to_lowercase().contains(&part)).collect();
    match found.len() {
        0 => Err(format!("no book matches \"{wanted}\"")),
        1 => Ok(found.remove(0)),
        _ => {
            let list: Vec<String> = found.iter().map(|b| format!("  {}  {}", b.id, b.title)).collect();
            Err(format!("several books match \"{wanted}\":\n{}", list.join("\n")))
        }
    }
}

/// The document for the book `wanted` names. With no window, pages are those
/// of the window the app opens with.
fn export(store: &Store, wanted: &str) -> Result<String, String> {
    let book = find(store, wanted)?;
    let vars = crate::app::stored_reader_vars(store).unwrap_or_default();
    let mut open = OpenBook::open(&book.file_path, vars).map_err(|e| format!("cannot open {}: {e}", book.file_path))?;
    let l = look();
    let size = PageSize {
        width: (crate::WINDOW.0 - 2.0 * l.margin_side).clamp(200.0, 37.0 * open.reader.font_size),
        height: (crate::WINDOW.1 - l.margin_top - l.margin_bottom).max(200.0),
    };
    document(store, &book, &mut open, size).map_err(|e| e.to_string())
}

/// The `export` command. True when it was written.
pub fn run(store: &Store, args: &[String]) -> bool {
    let (wanted, file) = match args {
        [wanted] => (wanted, None),
        [wanted, file] => (wanted, Some(file)),
        _ => {
            eprintln!("usage: bl-app export <book> [file.md]");
            return false;
        }
    };
    let written = export(store, wanted).and_then(|text| match file {
        Some(file) => std::fs::write(file, text).map_err(|e| format!("cannot write {file}: {e}")),
        None => {
            print!("{text}");
            Ok(())
        }
    });
    written.inspect_err(|e| eprintln!("{e}")).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::add_book::{add, tests::tiny_epub};

    #[test]
    fn the_suggested_name_is_valid_on_every_system() {
        assert_eq!(file_name(r#"a/b\c:d?e*f"g<h>i|j"#), "a-b-c-d-e-f-g-h-i-j.md");
        assert_eq!(file_name("Don Quijote, vol. 1"), "Don Quijote, vol. 1.md");
    }

    #[test]
    fn export_writes_a_books_highlights() {
        let dir = std::env::temp_dir().join(format!("bl-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        for title in ["A Tiny Book", "Another Book"] {
            let src = dir.join("in.epub");
            std::fs::write(&src, tiny_epub(title)).unwrap();
            add(&store, &dir.join("data"), &src, 1).unwrap();
        }
        let id = find(&store, "tiny").unwrap().id;
        store.toggle_highlight(&id, 1, "b0000", &(0..6), "Hello.", 1).unwrap();
        store.set_highlight_note(&id, 0, "b0000", &(0..5), "Hello", "greeting", 2).unwrap();

        let out = dir.join("out.md");
        assert!(run(&store, &["TINY".into(), out.display().to_string()]));
        assert_eq!(
            std::fs::read_to_string(&out).unwrap(),
            "# A Tiny Book\nA. Writer · 2 subrayados\n\
             \n## c1.xhtml\n\n> Hello\n\nNota: greeting\n\np. 1\n\
             \n## c2.xhtml\n\n> Hello.\n\np. 1\n"
        );
        assert!(find(&store, "book").unwrap_err().starts_with("several books match"));
        assert!(find(&store, "quijote").unwrap_err().starts_with("no book matches"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[gpui::test]
    fn e_in_the_highlight_list_saves_where_the_dialog_says(cx: &mut gpui::TestAppContext) {
        let dir = std::env::temp_dir().join(format!("bl-export-ui-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::open_in_memory().unwrap();
        let src = dir.join("in.epub");
        std::fs::write(&src, tiny_epub("A Tiny Book")).unwrap();
        let book = add(&store, &dir.join("data"), &src, 1).unwrap();
        store.toggle_highlight(&book.id, 0, "b0000", &(0..6), "Hello.", 1).unwrap();
        let store = std::rc::Rc::new(std::cell::RefCell::new(store));
        cx.update(|cx| cx.bind_keys(crate::key_bindings()));
        let voices = crate::app::synth_queue(&dir);
        let (_root, cx) = cx.add_window_view(|window, cx| crate::app::Root::new(store.clone(), voices, window, cx));
        cx.simulate_keystrokes("enter shift-h e");
        let out = dir.join("saved.md");
        cx.simulate_new_path_selection(|_| Some(out.clone()));
        cx.run_until_parked();
        assert!(std::fs::read_to_string(&out).unwrap().contains("> Hello.\n\np. 1\n"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
