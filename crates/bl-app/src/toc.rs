//! The contents panel: the generated index when the book has one (v1's or
//! written here), else the book's own; and writing one with Claude, in the
//! background, when the book's own contents are unusable.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use bl_ai::{Claude, outline};
use bl_epub::{
    Epub,
    outline::{TocVerdict, anchor_for_fragment, probe_book, toc_quality},
};
use bl_store::{Store, outline::OutlineEntry};

use crate::measure::now_ms;

/// One line of the panel.
#[derive(Debug, Clone, PartialEq)]
pub struct TocItem {
    pub label: String,
    pub depth: i64,
    pub chapter: usize,
    /// A block anchor (`b0012`) when known.
    pub anchor: Option<String>,
    /// A `#fragment` of the book's own contents, resolved when it is opened.
    pub fragment: Option<String>,
}

pub struct TocPanel {
    pub items: Vec<TocItem>,
    pub selected: usize,
    pub generated: bool,
    pub verdict: TocVerdict,
}

/// What the panel shows for a book.
pub fn panel(store: &Store, book_id: &str, epub: &Epub) -> TocPanel {
    let generated = store.outline(book_id).unwrap_or_default();
    let verdict = toc_quality(&epub.toc, epub.spine.len(), None);
    if !generated.is_empty() {
        return TocPanel {
            items: generated
                .into_iter()
                .map(|e| TocItem {
                    label: e.label,
                    depth: e.depth,
                    chapter: e.chapter_index.max(0) as usize,
                    anchor: Some(e.anchor_id),
                    fragment: None,
                })
                .collect(),
            selected: 0,
            generated: true,
            verdict,
        };
    }
    TocPanel {
        items: epub
            .toc
            .iter()
            .map(|t| TocItem {
                label: t.label.clone(),
                depth: t.depth as i64,
                chapter: t.chapter_index,
                anchor: None,
                fragment: t.anchor.clone(),
            })
            .collect(),
        selected: 0,
        generated: false,
        verdict,
    }
}

/// The ordinal of a block anchor (`b0012` → 12), for "where am I".
fn ordinal(anchor: &str) -> usize {
    anchor.trim_start_matches('b').parse().unwrap_or(0)
}

/// The entry the reader is in: the last one at or before (chapter, anchor).
pub fn current(items: &[TocItem], chapter: usize, anchor: Option<&str>) -> Option<usize> {
    let here = anchor.map_or(0, ordinal);
    items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            it.chapter < chapter
                || (it.chapter == chapter && it.anchor.as_deref().map_or(0, ordinal) <= here)
        })
        .map(|(i, _)| i)
        .last()
}

/// `current`, with the book's own `#fragment`s in that chapter resolved
/// first (unresolved, they all read as the chapter's start).
pub fn current_in(epub: &Epub, items: &[TocItem], chapter: usize, anchor: Option<&str>) -> Option<usize> {
    let resolved: Vec<TocItem> = items
        .iter()
        .map(|it| {
            let mut it = it.clone();
            if it.chapter == chapter && it.anchor.is_none() {
                it.anchor = target_anchor(epub, &it);
            }
            it
        })
        .collect();
    current(&resolved, chapter, anchor)
}

/// The block anchor an entry jumps to (resolving a book's own `#fragment`).
pub fn target_anchor(epub: &Epub, item: &TocItem) -> Option<String> {
    if let Some(a) = &item.anchor {
        return Some(a.clone());
    }
    let fragment = item.fragment.as_deref()?;
    let ch = epub.chapter(item.chapter).ok()?;
    anchor_for_fragment(&ch.body, fragment)
}

/// Messages from the generator thread.
pub enum OutlineMsg {
    Progress(usize, usize),
    Done(Result<usize, String>),
}

/// Writes the index of a book in the background: its own connection to the
/// library, its own Claude client; reports progress and the result.
pub fn generate_in_background(
    db: PathBuf,
    book_id: String,
    epub_path: String,
    title: String,
    language: String,
    model: Option<String>,
) -> Receiver<OutlineMsg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let result = (|| -> Result<usize, String> {
            let mut store = Store::open(&db).map_err(|e| e.to_string())?;
            let job = store.start_job("outline", Some(&book_id), now_ms()).map_err(|e| e.to_string())?;
            let outcome = (|| -> Result<usize, String> {
                let epub = Epub::open(&epub_path).map_err(|e| e.to_string())?;
                let probes = probe_book(&epub);
                if probes.is_empty() {
                    return Err("the book has no text to index".into());
                }
                let claude = Claude::from_keychain(model);
                let rows = outline::generate(&claude, &title, &language, &probes, |done, total| {
                    let _ = tx.send(OutlineMsg::Progress(done, total));
                })
                .map_err(|e| e.to_string())?;
                if rows.len() < outline::MIN_ENTRIES {
                    return Err(format!("only {} entries came back; the index was kept as it was", rows.len()));
                }
                let entries: Vec<OutlineEntry> = rows
                    .iter()
                    .map(|r| OutlineEntry {
                        chapter_index: r.chapter_index as i64,
                        anchor_id: r.anchor_id.clone(),
                        label: r.label.clone(),
                        depth: r.depth,
                    })
                    .collect();
                store
                    .replace_outline(&book_id, &entries, now_ms(), outline::PROMPT_VERSION, &claude.model)
                    .map_err(|e| e.to_string())?;
                Ok(entries.len())
            })();
            let _ = store.finish_job(&job, outcome.as_ref().err().map(String::as_str), now_ms());
            outcome
        })();
        let _ = tx.send(OutlineMsg::Done(result));
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(chapter: usize, anchor: &str) -> TocItem {
        TocItem {
            label: String::new(),
            depth: 0,
            chapter,
            anchor: Some(anchor.into()),
            fragment: None,
        }
    }

    #[test]
    fn the_current_entry_is_the_last_one_reached() {
        let items = vec![item(0, "b0000"), item(2, "b0000"), item(2, "b0040"), item(3, "b0000")];
        assert_eq!(current(&items, 2, Some("b0039")), Some(1));
        assert_eq!(current(&items, 2, Some("b0040")), Some(2));
        assert_eq!(current(&items, 1, Some("b0005")), Some(0));
        assert_eq!(current(&items, 9, None), Some(3));
    }

    /// A book's own contents point into a chapter by `#fragment`: the entry
    /// the reader is in is the one whose fragment the page has reached, not
    /// the chapter's last. Skipped without the reader's library.
    #[test]
    fn a_book_s_own_entries_inside_a_chapter_are_told_apart() {
        let Ok(home) = std::env::var("HOME") else { return };
        let path = format!(
            "{home}/Library/Application Support/book-learning-rs/books/epub-f5fec35a883c2f85.epub"
        );
        let Ok(epub) = Epub::open(&path) else { return };
        let items: Vec<TocItem> = epub
            .toc
            .iter()
            .map(|t| TocItem {
                label: t.label.clone(),
                depth: t.depth as i64,
                chapter: t.chapter_index,
                anchor: None,
                fragment: t.anchor.clone(),
            })
            .collect();
        // A chapter with two entries or more, told apart by fragments.
        let Some((first, second)) = items.windows(2).enumerate().find_map(|(i, w)| {
            (w[0].chapter == w[1].chapter && w[0].fragment.is_some() && w[1].fragment.is_some()).then_some((i, i + 1))
        }) else {
            return;
        };
        let at = |i: usize| target_anchor(&epub, &items[i]).expect("the fragment resolves");
        assert_ne!(at(first), at(second));
        let ch = items[first].chapter;
        assert_eq!(current_in(&epub, &items, ch, Some(&at(first))), Some(first));
        assert_eq!(current_in(&epub, &items, ch, Some(&at(second))), Some(second));
    }
}
