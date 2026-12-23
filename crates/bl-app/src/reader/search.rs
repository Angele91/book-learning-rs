//! ⌘F: searching inside the open book, in a panel over the page's top right.

use std::ops::Range;

use gpui::{Context, Div, ElementId, FontWeight, HighlightStyle, Stateful, StyledText, Window, div, prelude::*, px};

use super::{Reader, toc};
use crate::theme::look;

/// Results listed; past it the count says there are more.
pub(crate) const MAX: usize = 100;

pub(super) struct Search {
    query: String,
    hits: Vec<Found>,
    selected: usize,
    more: bool,
    /// The book is known to have its rows in the store.
    indexed: bool,
}

/// One place the query is in the book.
struct Found {
    chapter: usize,
    chapter_name: String,
    anchor: String,
    /// Bytes of the anchor's text.
    range: Range<usize>,
    /// From 0, in its chapter.
    page: usize,
    snippet: String,
    /// Where the match is in `snippet`.
    emphasis: Range<usize>,
}

impl Reader {
    pub(super) fn toggle_search(&mut self, _: &super::ToggleSearch, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() {
            self.close_search(window, cx);
            return;
        }
        self.search = Some(Search { query: String::new(), hits: Vec::new(), selected: 0, more: false, indexed: false });
        self.found = None;
        self.search_box.update(cx, |b, cx| b.clear(cx));
        let focus = gpui::Focusable::focus_handle(self.search_box.read(cx), cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    pub(super) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// The box changed: search again.
    pub(super) fn run_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search_box.read(cx).content.clone();
        let Some(search) = &mut self.search else { return };
        let Some(store) = &self.store else { return };
        if search.query == query {
            return;
        }
        search.query = query.clone();
        let store = store.borrow();
        // A book added before the search existed is indexed now.
        if !search.indexed {
            search.indexed = store.has_search_index(&self.book_id).unwrap_or(false)
                || crate::add_book::index(&store, &self.book_id, &self.book.epub).is_ok();
        }
        let blocks = store.search_blocks(&query, Some(&self.book_id), MAX + 1).unwrap_or_default();
        let names = toc::panel(&store, &self.book_id, &self.book.epub).items;
        drop(store);
        let size = self.page_size(window);
        let mut hits = Vec::new();
        for block in &blocks {
            let chapter = (block.chapter.max(0) as usize).min(self.book.chapters().saturating_sub(1));
            let chapter_name = chapter_name(&names, chapter);
            for range in &block.matches {
                if hits.len() > MAX {
                    break;
                }
                let layout = self.book.layout(chapter, size);
                let page = layout
                    .page_of_range(&block.anchor_id, range)
                    .or_else(|| layout.page_of_anchor(&block.anchor_id))
                    .unwrap_or(0);
                let (snippet, emphasis) = snippet(&block.text, range);
                hits.push(Found {
                    chapter,
                    chapter_name: chapter_name.clone(),
                    anchor: block.anchor_id.clone(),
                    range: range.clone(),
                    page,
                    snippet,
                    emphasis,
                });
            }
        }
        if let Some(search) = &mut self.search {
            search.more = hits.len() > MAX;
            hits.truncate(MAX);
            search.hits = hits;
            search.selected = 0;
        }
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

    /// Enter: to the result's page, with the match lit; the panel closes.
    fn search_open(&mut self, _: &super::SearchOpen, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hit) = self.search.as_ref().and_then(|s| s.hits.get(s.selected)) else { return };
        let (chapter, anchor, range) = (hit.chapter, hit.anchor.clone(), hit.range.clone());
        self.close_search(window, cx);
        self.go_to_match(chapter, anchor, range, window, cx);
    }

    /// To the page holding a match, with it lit.
    pub(crate) fn go_to_match(&mut self, chapter: usize, anchor: String, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        // Laid out again: the window may have changed since the search.
        let size = self.page_size(window);
        let layout = self.book.layout(chapter, size);
        self.chapter = chapter;
        self.page = layout.page_of_range(&anchor, &range).or_else(|| layout.page_of_anchor(&anchor)).unwrap_or(0);
        self.pending_anchor = None;
        self.pending_last_page = false;
        self.found = Some((chapter, anchor, range));
        self.restart_voice_here(window, cx);
        cx.notify();
    }

    pub(super) fn search_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = self.search.as_ref()?;
        let rows = s.hits.iter().enumerate().map(|(i, h)| {
            let new_chapter = i == 0 || s.hits[i - 1].chapter != h.chapter;
            div()
                .id(("search-hit", i))
                .flex_none()
                .flex()
                .flex_col()
                .gap(look().sp(4.0))
                .when(new_chapter, |d| {
                    d.child(
                        div()
                            .pt(px(if i == 0 { 0.0 } else { 8.0 }))
                            .text_size(look().fs(11.0))
                            .text_color(look().muted)
                            .child(h.chapter_name.clone()),
                    )
                })
                .child(
                    card(("search-card", i), i == s.selected)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(s) = &mut this.search {
                                s.selected = i;
                            }
                            this.search_open(&super::SearchOpen, window, cx);
                        }))
                        .flex()
                        .flex_col()
                        .gap(look().sp(4.0))
                        .child(snippet_text(&h.snippet, &h.emphasis))
                        .child(
                            div()
                                .text_size(look().fs(11.0))
                                .text_color(look().muted)
                                .child(format!("página {}", h.page + 1)),
                        ),
                )
        });
        let count = match s.hits.len() {
            0 if s.query.is_empty() => String::new(),
            0 => "Sin resultados".into(),
            n => format!("{} de {n}{}", s.selected + 1, if s.more { "+" } else { "" }),
        };
        let (_, height) = self.viewport.get();
        Some(
            div()
                .key_context("Search")
                .on_action(cx.listener(|this, _: &super::SearchUp, _, cx| this.search_move(-1, cx)))
                .on_action(cx.listener(|this, _: &super::SearchDown, _, cx| this.search_move(1, cx)))
                .on_action(cx.listener(Self::search_open))
                .on_action(cx.listener(|this, _: &super::SearchClose, window, cx| this.close_search(window, cx)))
                .on_action(cx.listener(Self::toggle_search))
                // Clicks and the pointer stay off the page underneath.
                .occlude()
                .absolute()
                .top(px(16.0))
                .right(px(16.0))
                .w(px(380.0))
                .max_h(px((height - 100.0).max(200.0)))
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
                        .id("search-list")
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
                        .child("↑ ↓ elegir · Enter ir a la página · Esc cerrar"),
                )
                .into_any_element(),
        )
    }

    /// (results listed, chosen one), while the panel is open (tests).
    #[cfg(test)]
    pub fn search_state(&self) -> Option<(usize, usize)> {
        self.search.as_ref().map(|s| (s.hits.len(), s.selected))
    }
}

/// The contents entry that points into this file, else the one before it.
pub(crate) fn chapter_name(names: &[toc::TocItem], chapter: usize) -> String {
    names
        .iter()
        .find(|i| i.chapter == chapter)
        .or_else(|| names.iter().rfind(|i| i.chapter < chapter))
        .map_or_else(|| format!("Capítulo {}", chapter + 1), |i| i.label.clone())
}

/// A result's box.
pub(crate) fn card(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .p(look().sp(8.0))
        .rounded(look().r(6.0))
        .bg(if selected { look().accent.alpha(0.2) } else { look().tint.alpha(0.03) })
        .cursor_pointer()
}

/// A result's snippet, with the match emphasised.
pub(crate) fn snippet_text(snippet: &str, emphasis: &Range<usize>) -> Div {
    let style = HighlightStyle {
        color: Some(look().accent.into()),
        font_weight: Some(FontWeight::BOLD),
        ..Default::default()
    };
    div()
        .text_size(look().fs(13.0))
        .line_height(look().fs(19.0))
        .text_color(look().text)
        .child(StyledText::new(snippet.to_string()).with_highlights([(emphasis.clone(), style)]))
}

/// The sentence around `m`, cut to a few words each side, and where the match
/// is in it.
pub(crate) fn snippet(text: &str, m: &Range<usize>) -> (String, Range<usize>) {
    let sentence = bl_core::speech::sentences(text)
        .into_iter()
        .find(|s| s.contains(&m.start))
        .unwrap_or(0..text.len());
    let one_line = |s: &str| {
        let mut out = String::new();
        for c in s.chars() {
            if !c.is_whitespace() {
                out.push(c);
            } else if !out.ends_with(' ') {
                out.push(' ');
            }
        }
        out
    };
    let mut before = one_line(&text[sentence.start..m.start]).trim_start().to_string();
    if let Some((cut, _)) = before.char_indices().rev().nth(40) {
        before = format!("…{}", &before[cut..]);
    }
    let mut after = one_line(&text[m.end..sentence.end.max(m.end)]).trim_end().to_string();
    if let Some((cut, _)) = after.char_indices().nth(60) {
        after = format!("{}…", &after[..cut]);
    }
    let hit = one_line(&text[m.clone()]);
    let emphasis = before.len()..before.len() + hit.len();
    (format!("{before}{hit}{after}"), emphasis)
}
