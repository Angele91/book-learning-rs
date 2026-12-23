//! Right click on a word: a small window under it with what it means.

use std::ops::Range;
use std::time::Duration;

use bl_core::dictionary::{Definition, Query, Source, first_definition};
use bl_layout::ChapterLayout;
use gpui::{AnimationExt as _, Context, Div, Pixels, SharedString, Window, div, prelude::*, px};

use super::{Reader, TOC_W};
use crate::measure::now_ms;
use crate::theme::look;

const WIDTH: f32 = 360.0;
/// The most of a definition shown: the system's dictionary gives whole pages.
const MAX_CHARS: usize = 700;
/// The language definitions are written in: the app's.
pub(crate) const LANGUAGE: &str = "es";

/// What each source answers with (fakes in tests).
#[derive(Clone, Copy)]
pub(crate) struct Sources {
    /// `Err` when Claude could not be asked: not cached.
    pub haiku: fn(&Query) -> Result<Option<Definition>, String>,
    pub wiktionary: fn(&Query) -> Option<Definition>,
    pub system: fn(&str) -> Option<Definition>,
}

impl Default for Sources {
    fn default() -> Self {
        Sources { haiku: ask_haiku, wiktionary: wiktionary_definition, system: ask_system }
    }
}

fn ask_haiku(query: &Query) -> Result<Option<Definition>, String> {
    let claude = bl_ai::Claude::from_keychain(Some(bl_ai::dictionary::MODEL.into()));
    bl_ai::dictionary::lookup(&claude, query).map_err(|e| e.to_string())
}

fn wiktionary_definition(query: &Query) -> Option<Definition> {
    crate::wiktionary::lookup(&crate::data_dir::resolve(), query)
}

fn ask_system(word: &str) -> Option<Definition> {
    bl_dict::system_definition(word).map(|definition| Definition {
        lemma: word.to_string(),
        part_of_speech: String::new(),
        definition,
        in_context: None,
    })
}

/// The window: the word it hangs from, and what was found.
pub(super) struct Lookup {
    chapter: usize,
    page: usize,
    /// As written on the page.
    word: String,
    anchor: String,
    /// Bytes of the anchor's text.
    range: Range<usize>,
    /// `None` while looking.
    found: Option<Option<(Source, Definition)>>,
    /// Which lookup this is: a late answer for another one is not shown.
    serial: u64,
}

impl Reader {
    /// Right click: the word under the pointer, looked up.
    pub(super) fn look_up_at(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving || self.note_for.is_some() {
            return;
        }
        let layout = self.current(window);
        let (vw, _) = self.viewport.get();
        let left = ((vw - layout.page.width) / 2.0).max(look().margin_side);
        let side = if self.side_open() { TOC_W } else { 0.0 };
        let (x, y) = (f32::from(position.x) - side - left, f32::from(position.y) - look().margin_top);
        let page = self.page;
        let hit = |anchor: &str, range: &Range<usize>| {
            layout
                .anchor_rects(anchor, range)
                .iter()
                .any(|r| r.page == page && x >= r.x && x <= r.x + r.width && y >= r.y && y <= r.y + r.height)
        };
        let Ok(chapter) = self.book.epub.chapter(self.chapter) else { return };
        for (el, block) in bl_epub::anchors::blocks_with_elements(&chapter.body) {
            let pre = el.local_name().eq_ignore_ascii_case("pre");
            for u in bl_core::speech::utterances(&block.text, pre) {
                if !hit(&block.anchor_id, &u.range) {
                    continue;
                }
                let sentence = &block.text[u.range.clone()];
                for word in bl_core::dictionary::words(sentence) {
                    let range = u.range.start + word.start..u.range.start + word.end;
                    if hit(&block.anchor_id, &range) {
                        let clean = |s: &str| s.replace('\u{ad}', "");
                        let query = Query {
                            word: clean(&sentence[word]),
                            sentence: clean(sentence.trim()),
                            title: self.title.clone(),
                            language: LANGUAGE.into(),
                            book_language: self.book.epub.meta.language.clone(),
                        };
                        self.look_up(block.anchor_id.clone(), range, query, window, cx);
                        return;
                    }
                }
            }
        }
    }

    fn look_up(&mut self, anchor: String, range: Range<usize>, query: Query, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.lookups += 1;
        let serial = self.lookups;
        self.lookup = Some(Lookup { chapter: self.chapter, page: self.page, word: query.word.clone(), anchor, range, found: None, serial });
        let (order, cached) = match &self.store {
            Some(store) => {
                let store = store.borrow();
                let cached = store.definition(&self.book_id, &query.sentence, &query.word).ok().flatten();
                (crate::prefs::dictionary_order(&store), cached)
            }
            None => (bl_core::dictionary::DEFAULT_ORDER, None),
        };
        let sources = self.sources;
        let task = cx.background_executor().spawn(async move {
            // Haiku's new answer, to be kept.
            let mut fresh = None;
            let found = first_definition(&order, |source| match source {
                Source::Haiku => cached.clone().unwrap_or_else(|| match (sources.haiku)(&query) {
                    Ok(answer) => {
                        fresh = Some(answer.clone());
                        answer
                    }
                    Err(e) => {
                        eprintln!("dictionary: {e}");
                        None
                    }
                }),
                Source::Wiktionary => (sources.wiktionary)(&query),
                Source::System => (sources.system)(&query.word),
            });
            (found, fresh, query)
        });
        cx.spawn(async move |this, cx| {
            let (found, fresh, query) = task.await;
            let _ = this.update(cx, |this, cx| {
                if let (Some(answer), Some(store)) = (fresh, &this.store) {
                    let _ = store
                        .borrow()
                        .save_definition(&this.book_id, &query.sentence, &query.word, answer.as_ref(), now_ms());
                }
                if let Some(l) = this.lookup.as_mut().filter(|l| l.serial == serial) {
                    l.found = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The word's mark and the window under it (over it near the foot). A
    /// turned page takes them away.
    pub(super) fn lookup_view(&mut self, layout: &ChapterLayout, left: f32) -> Option<[gpui::AnyElement; 2]> {
        if self.lookup.as_ref().is_some_and(|l| (l.chapter, l.page) != (self.chapter, self.page)) {
            self.lookup = None;
        }
        let l = self.lookup.as_ref()?;
        let word = layout.anchor_rects(&l.anchor, &l.range).into_iter().find(|r| r.page == l.page)?;
        let (vw, vh) = self.viewport.get();
        // The lemma sits right under the word it was looked up from.
        let x = (left + word.x - f32::from(look().sp(16.0))).min(vw - WIDTH - 8.0).max(8.0);
        let top = look().margin_top + word.y;
        let above = top > vh * 0.6;
        // A new lookup is a new window: its motion plays again.
        let serial = l.serial as usize;
        let arrive = || gpui::Animation::new(Duration::from_millis(220)).with_easing(gpui::ease_out_quint());
        let label = |text: &'static str| div().text_size(look().fs(11.0)).text_color(look().muted).child(text);
        let heading = |text: String| {
            div()
                .when_some(crate::library::book_font(), |d, f| d.font_family(f))
                .text_size(look().fs(20.0))
                .text_color(look().text)
                .child(text)
        };
        let body = |text: &str| {
            let text: SharedString = match text.char_indices().nth(MAX_CHARS) {
                Some((i, _)) => format!("{}…", &text[..i]).into(),
                None => text.to_string().into(),
            };
            div().text_size(look().fs(14.0)).line_height(look().fs(20.0)).text_color(look().text).child(text)
        };
        let section = |label: Div, text: Div| div().flex().flex_col().gap(look().sp(2.0)).child(label).child(text);
        // What was found comes in after the window, the passage's sense last.
        let fade = |id: &'static str, delay: f32, el: Div| {
            el.with_animation((id, serial), gpui::Animation::new(Duration::from_millis(380)), move |d, t| {
                d.opacity(((t - delay) / (1.0 - delay)).clamp(0.0, 1.0))
            })
        };
        let mut content = div().flex().flex_col().gap(look().sp(10.0));
        let mut source = None;
        match &l.found {
            // The word is there at once; a quick answer never shows the wait.
            None => {
                content = content.child(heading(l.word.clone())).child(
                    div()
                        .child(label("Buscando…").with_animation(
                            ("lookup-pulse", serial),
                            gpui::Animation::new(Duration::from_millis(1100))
                                .repeat()
                                .with_easing(gpui::pulsating_between(0.35, 1.0)),
                            |d, t| d.opacity(t),
                        ))
                        .with_animation(("lookup-wait", serial), gpui::Animation::new(Duration::from_millis(450)), |d, t| {
                            d.opacity(((t - 0.4) / 0.6).max(0.0))
                        }),
                )
            }
            Some(None) => {
                content = content
                    .child(heading(l.word.clone()))
                    .child(fade("lookup-none", 0.0, body("Ninguna fuente la conoce.").text_color(look().muted)))
            }
            Some(Some((from, d))) => {
                source = Some(match from {
                    Source::Haiku => "Fuente: Haiku",
                    Source::Wiktionary => "Fuente: Wikcionario",
                    Source::System => "Fuente: diccionario del sistema",
                });
                // «ensillaba» under «ensillar»: what was on the page stays in sight.
                let written = (d.lemma.to_lowercase() != l.word.to_lowercase()).then(|| format!("«{}»", l.word));
                let small = |text: String| div().text_size(look().fs(12.0)).text_color(look().muted).child(text);
                content = content
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_baseline()
                            .gap(look().sp(8.0))
                            .child(heading(d.lemma.clone()))
                            .child(small(d.part_of_speech.clone()))
                            .children(written.map(small)),
                    )
                    .child(fade("lookup-def", 0.0, section(label("Diccionario"), body(&d.definition))))
                    .children(d.in_context.as_deref().map(|t| {
                        // In the book's own face: this sense belongs to the page.
                        let passage = body(t)
                            .when_some(crate::library::book_font(), |d, f| d.font_family(f))
                            .text_size(look().fs(15.0))
                            .line_height(look().fs(22.0));
                        fade("lookup-passage", 0.4, section(label("En este pasaje").text_color(look().ideas), passage))
                    }));
            }
        }
        let rest = if above { vh - top + 6.0 } else { top + word.height + 6.0 };
        let window = div()
            // Clicks on it stay off the page underneath.
            .occlude()
            .absolute()
            .left(px(x))
            .w(px(WIDTH))
            .p(look().sp(16.0))
            .rounded(look().r(8.0))
            .bg(look().raised)
            .border_1()
            .border_color(look().rule_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(look().sp(12.0))
            .child(content)
            .child(
                div()
                    .pt(look().sp(10.0))
                    .border_t_1()
                    .border_color(look().rule)
                    .flex()
                    .justify_between()
                    .gap(look().sp(12.0))
                    .child(label(source.unwrap_or_default()))
                    .child(label("Esc cerrar")),
            )
            // Out of the word: it starts against it and settles a little away.
            .with_animation(("lookup-in", serial), arrive(), move |d, t| {
                let at = px(rest - 6.0 * (1.0 - t));
                (if above { d.bottom(at) } else { d.top(at) }).opacity(t)
            });
        // The word looked up, marked on the page while its window is open.
        let mark = div()
            .absolute()
            .left(px(left + word.x - 2.0))
            .top(px(top))
            .w(px(word.width + 4.0))
            .h(px(word.height))
            .rounded(look().r(3.0))
            .bg(look().accent.alpha(0.24))
            .with_animation(("lookup-word", serial), arrive(), |d, t| d.opacity(t));
        Some([mark.into_any_element(), window.into_any_element()])
    }

    /// What the window says, line by line, while it is open (tests).
    #[cfg(test)]
    pub fn lookup_shown(&self) -> Option<Vec<String>> {
        Some(match &self.lookup.as_ref()?.found {
            None => vec!["Buscando…".into()],
            Some(None) => vec!["Sin definición".into()],
            Some(Some((from, d))) => [Some(d.lemma.clone()), Some(d.definition.clone()), d.in_context.clone(), Some(from.key().into())]
                .into_iter()
                .flatten()
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc, sync::atomic::{AtomicUsize, Ordering}};

    use bl_store::{Store, library::{Book, upsert_book}};
    use gpui::{Modifiers, MouseButton, TestAppContext};

    use super::*;

    static ASKED: AtomicUsize = AtomicUsize::new(0);

    #[gpui::test]
    fn a_right_click_on_a_word_shows_its_definition(cx: &mut TestAppContext) {
        let dir = std::env::temp_dir().join(format!("bl-app-dictionary-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tiny.epub");
        std::fs::write(&path, crate::add_book::tests::tiny_epub("Tiny")).unwrap();
        let path = path.display().to_string();
        let store = Store::open_in_memory().unwrap();
        let book = Book {
            id: "bk".into(),
            title: "Tiny".into(),
            author: None,
            language: Some("en".into()),
            file_path: path.clone(),
            cover_path: None,
            added_at: 1,
            last_opened_at: None,
            spine_count: 2,
        };
        upsert_book(store.conn(), &book).unwrap();
        let store = Rc::new(RefCell::new(store));
        cx.update(|cx| cx.bind_keys(crate::key_bindings()));
        let open = crate::book::OpenBook::open(&path, crate::theme::reader_vars()).unwrap();
        let (reader, cx) =
            cx.add_window_view(|window, cx| Reader::new(open, "bk".into(), Some(store.clone()), 0, None, None, window, cx));
        reader.update(cx, |r, _| {
            r.sources = Sources {
                haiku: |q| {
                    ASKED.fetch_add(1, Ordering::SeqCst);
                    Ok(Some(Definition {
                        lemma: q.word.to_lowercase(),
                        part_of_speech: "interjección".into(),
                        definition: "Saludo.".into(),
                        in_context: Some(format!("En «{}», saluda.", q.sentence)),
                    }))
                },
                wiktionary: |_| None,
                system: |_| None,
            }
        });
        let word = reader.update_in(cx, |r, window, _| {
            let layout = r.current(window);
            let rect = layout
                .blocks
                .iter()
                .filter_map(|b| b.anchor.clone())
                .find_map(|a| layout.anchor_rects(&a, &(0..5)).first().copied())
                .expect("«Hello» is on the page");
            let (vw, _) = r.viewport.get();
            let left = ((vw - layout.page.width) / 2.0).max(look().margin_side);
            gpui::point(px(left + rect.x + rect.width / 2.0), px(look().margin_top + rect.y + rect.height / 2.0))
        });
        for _ in 0..2 {
            cx.simulate_mouse_down(word, MouseButton::Right, Modifiers::none());
            cx.simulate_mouse_up(word, MouseButton::Right, Modifiers::none());
            cx.run_until_parked();
            assert_eq!(
                reader.read_with(cx, |r, _| r.lookup_shown()),
                Some(vec!["hello".into(), "Saludo.".into(), "En «Hello.», saluda.".into(), "haiku".into()])
            );
            cx.simulate_keystrokes("escape");
            assert_eq!(reader.read_with(cx, |r, _| r.lookup_shown()), None, "Esc closes it");
        }
        assert_eq!(ASKED.load(Ordering::SeqCst), 1, "the second time it comes from the store");

        // A click elsewhere closes it and highlights nothing; so does a page turn.
        cx.simulate_mouse_down(word, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(word, MouseButton::Right, Modifiers::none());
        cx.simulate_click(word, Modifiers::none());
        assert_eq!(reader.read_with(cx, |r, _| r.lookup_shown()), None);
        assert!(store.borrow().highlights("bk", 0).unwrap().is_empty());
        cx.simulate_mouse_down(word, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(word, MouseButton::Right, Modifiers::none());
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(reader.read_with(cx, |r, _| r.lookup_shown()), None);
    }
}
