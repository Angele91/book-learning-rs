//! ⌘F in the library: searching every book, in a panel over the shelves.

use std::{collections::HashMap, ops::Range};

use gpui::{Context, FontWeight, Focusable as _, SharedString, Window, div, prelude::*, px};

use super::{Library, OpenHit, shown_title};
use crate::{
    reader::{MAX_HITS, SearchClose, SearchDown, SearchOpen, SearchUp, ToggleSearch, card, chapter_name, snippet, snippet_text},
    theme::look,
    toc::{self, TocItem},
};

#[derive(Default)]
pub(super) struct Search {
    query: String,
    /// In screen order: each book's together, the books as the library lists them.
    hits: Vec<Found>,
    selected: usize,
    more: bool,
    /// Each book's contents, read once while the panel is open.
    names: HashMap<String, Vec<TocItem>>,
}

/// One place the query is in a book.
struct Found {
    /// Index into the library's entries.
    book: usize,
    chapter: usize,
    chapter_name: String,
    anchor: String,
    /// Bytes of the anchor's text.
    range: Range<usize>,
    snippet: String,
    /// Where the match is in `snippet`.
    emphasis: Range<usize>,
}

impl Library {
    pub(super) fn toggle_search(&mut self, _: &ToggleSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() {
            self.close_search(window, cx);
            return;
        }
        self.search = Some(Search::default());
        self.search_box.update(cx, |b, cx| b.clear(cx));
        let focus = self.search_box.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self.index_missing(cx);
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Books added before the search existed are indexed now: each is read off
    /// the window's thread, then stored.
    fn index_missing(&mut self, cx: &mut Context<Self>) {
        if self.indexing.is_some() {
            return;
        }
        let store = self.store.borrow();
        let missing: Vec<(String, String)> = self
            .entries
            .iter()
            .filter(|e| !store.has_search_index(&e.book.id).unwrap_or(false))
            .map(|e| (e.book.id.clone(), e.book.file_path.clone()))
            .collect();
        drop(store);
        if missing.is_empty() {
            return;
        }
        self.indexing = Some(cx.spawn(async move |this, cx| {
            for (id, path) in missing {
                let blocks = cx
                    .background_executor()
                    .spawn(async move { bl_epub::Epub::open(&path).ok().map(|epub| crate::add_book::blocks(&epub)) })
                    .await;
                if let Some(blocks) = blocks {
                    let _ = this.update(cx, |lib, _| lib.store.borrow().index_blocks(&id, &blocks));
                }
            }
            let _ = this.update(cx, |lib, cx| {
                lib.indexing = None;
                lib.run_search(cx);
                cx.notify();
            });
        }));
    }

    /// The box changed, or the books are ready: search.
    pub(super) fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search_box.read(cx).content.clone();
        if self.indexing.is_some() {
            return;
        }
        let Some(search) = &mut self.search else { return };
        if search.query == query {
            return;
        }
        search.query = query.clone();
        let store = self.store.borrow();
        let blocks = store.search_blocks(&query, None, MAX_HITS + 1).unwrap_or_default();
        let mut hits = Vec::new();
        for (book, e) in self.entries.iter().enumerate() {
            for block in blocks.iter().filter(|b| b.book_id == e.book.id) {
                let chapter = block.chapter.max(0) as usize;
                let names = search.names.entry(block.book_id.clone()).or_insert_with(|| {
                    bl_epub::Epub::open(&e.book.file_path)
                        .map(|epub| toc::panel(&store, &block.book_id, &epub).items)
                        .unwrap_or_default()
                });
                let chapter_name = chapter_name(names, chapter);
                for range in &block.matches {
                    let (snippet, emphasis) = snippet(&block.text, range);
                    hits.push(Found {
                        book,
                        chapter,
                        chapter_name: chapter_name.clone(),
                        anchor: block.anchor_id.clone(),
                        range: range.clone(),
                        snippet,
                        emphasis,
                    });
                }
            }
        }
        search.more = hits.len() > MAX_HITS;
        hits.truncate(MAX_HITS);
        search.hits = hits;
        search.selected = 0;
        self.search_scroll.scroll_to_item(0);
        cx.notify();
    }

    fn search_move(&mut self, d: isize, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.search
            && !s.hits.is_empty()
        {
            s.selected = (s.selected as isize + d).clamp(0, s.hits.len() as isize - 1) as usize;
            self.search_scroll.scroll_to_item(s.selected);
            cx.notify();
        }
    }

    /// Enter: the result's book, on its page; the panel closes.
    fn search_open(&mut self, _: &SearchOpen, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.search.as_ref().and_then(|s| s.hits.get(s.selected)) else { return };
        let open = OpenHit {
            book_id: self.entries[hit.book].book.id.clone(),
            chapter: hit.chapter,
            anchor: hit.anchor.clone(),
            range: hit.range.clone(),
        };
        self.close_search(window, cx);
        cx.emit(open);
    }

    pub(super) fn search_view(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.search.as_ref()?;
        let rows = s.hits.iter().enumerate().map(|(i, h)| {
            let new_book = i == 0 || s.hits[i - 1].book != h.book;
            let header = new_book.then(|| {
                let book = &self.entries[h.book].book;
                let n = s.hits.iter().filter(|o| o.book == h.book).count();
                let about = match &book.author {
                    Some(author) => format!("{author} · {n}"),
                    None => n.to_string(),
                };
                div()
                    .pt(px(if i == 0 { 0.0 } else { 8.0 }))
                    .flex()
                    .justify_between()
                    .gap(look().sp(16.0))
                    .text_size(look().fs(13.0))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look().text)
                            .child(SharedString::from(shown_title(&book.title))),
                    )
                    .child(div().flex_none().text_color(look().muted).child(about))
            });
            div().id(("library-hit", i)).flex_none().flex().flex_col().gap(look().sp(4.0)).children(header).child(
                card(("library-card", i), i == s.selected)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(s) = &mut this.search {
                            s.selected = i;
                        }
                        this.search_open(&SearchOpen, window, cx);
                    }))
                    .flex()
                    .items_start()
                    .gap(look().sp(16.0))
                    .child(snippet_text(&h.snippet, &h.emphasis).flex_1().min_w(px(0.0)))
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(180.0))
                            .truncate()
                            .text_size(look().fs(11.0))
                            .text_color(look().muted)
                            .child(h.chapter_name.clone()),
                    ),
            )
        });
        let count = if self.indexing.is_some() {
            "Preparando la búsqueda…".into()
        } else if s.hits.is_empty() {
            if s.query.is_empty() { String::new() } else { "Sin resultados".into() }
        } else {
            let books = 1 + s.hits.windows(2).filter(|w| w[0].book != w[1].book).count();
            format!(
                "{}{} en {books} {}",
                s.hits.len(),
                if s.more { "+" } else { "" },
                if books == 1 { "libro" } else { "libros" }
            )
        };
        let height = f32::from(window.viewport_size().height);
        let panel = div()
            .key_context("Search")
            .on_action(cx.listener(|this, _: &SearchUp, _, cx| this.search_move(-1, cx)))
            .on_action(cx.listener(|this, _: &SearchDown, _, cx| this.search_move(1, cx)))
            .on_action(cx.listener(Self::search_open))
            .on_action(cx.listener(|this, _: &SearchClose, window, cx| this.close_search(window, cx)))
            .on_action(cx.listener(Self::toggle_search))
            // Clicks and the pointer stay off the shelves underneath.
            .occlude()
            .w(px(640.0))
            .max_h(px((height - 144.0).max(200.0)))
            .p(look().sp(16.0))
            .rounded(look().r(8.0))
            .bg(look().raised)
            .border_1()
            .border_color(look().rule_strong)
            .flex()
            .flex_col()
            .gap(look().sp(8.0))
            .child(self.search_box.clone())
            .child(div().text_size(look().fs(12.0)).text_color(look().muted).child(count))
            .child(
                div()
                    .id("library-search-list")
                    .track_scroll(&self.search_scroll)
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(look().sp(6.0))
                    .children(rows),
            )
            .child(
                div()
                    .text_size(look().fs(12.0))
                    .text_color(look().muted)
                    .child("↑ ↓ elegir · Enter abrir el libro en esa página · Esc cerrar"),
            );
        Some(div().absolute().top(px(72.0)).left_0().right_0().flex().justify_center().child(panel).into_any_element())
    }

    /// ((title, results) by book, chosen result), while the panel is open (tests).
    #[cfg(test)]
    pub fn search_state(&self) -> Option<(Vec<(String, usize)>, usize)> {
        let s = self.search.as_ref()?;
        let books = s
            .hits
            .chunk_by(|a, b| a.book == b.book)
            .map(|c| (self.entries[c[0].book].book.title.clone(), c.len()))
            .collect();
        Some((books, s.selected))
    }
}
