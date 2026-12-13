//! A book as a map of its chapters (v1's chapter map, without the bosses).
//!
//! One node per chapter, in the spine's order, so a book's standing is one
//! glance. Each node carries three rings, outermost first: how much of the
//! chapter was read, how many ideas it produced (against the busiest chapter
//! of the book), and what share of those stand at the top tier (written
//! recall). Where the reader is now is a marker, never folded into the rings.
//! ← → move, ↑ ↓ change row, Enter opens the book there, Esc goes back.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use bl_store::{Store, reading::ChapterStanding};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, PathBuilder, SharedString, Window, actions, canvas,
    div, point, prelude::*, px,
};

use crate::theme::look;

actions!(chapter_map, [MapNext, MapPrevious, MapUp, MapDown, MapOpen, MapClose]);

pub struct MapClosed;
/// Open the book at this chapter.
pub struct OpenChapter(pub String, pub usize);

const NODE_W: f32 = 132.0;
const GAP: f32 = 14.0;

/// What the book's file says about one chapter.
#[derive(Clone, Default)]
struct Shape {
    /// Paragraphs (anchors) in it.
    blocks: i64,
    title: Option<String>,
}

pub struct ChapterMap {
    focus: FocusHandle,
    book_id: String,
    title: String,
    /// The chapter the reader is in.
    current: usize,
    shapes: Option<Vec<Shape>>,
    standing: HashMap<i64, ChapterStanding>,
    selected: usize,
    scroll: gpui::ScrollHandle,
    _load: Option<gpui::Task<()>>,
}

impl EventEmitter<MapClosed> for ChapterMap {}
impl EventEmitter<OpenChapter> for ChapterMap {}

impl Focusable for ChapterMap {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The three rings' fractions for a chapter: read, ideas, at the top tier.
fn rings(shape: &Shape, s: Option<&ChapterStanding>, most_ideas: i64) -> (f32, f32, f32) {
    let Some(s) = s else { return (0.0, 0.0, 0.0) };
    let read = if s.read {
        1.0
    } else if shape.blocks > 0 {
        (s.seen_blocks as f32 / shape.blocks as f32).min(1.0)
    } else {
        0.0
    };
    let ideas = if most_ideas > 0 { s.concepts as f32 / most_ideas as f32 } else { 0.0 };
    let top = if s.concepts > 0 { s.at_top as f32 / s.concepts as f32 } else { 0.0 };
    (read, ideas, top)
}

/// The chapter in one sentence: the rings' tooltip.
fn sentence(n: usize, shape: &Shape, s: Option<&ChapterStanding>, r: (f32, f32, f32)) -> String {
    let name = shape.title.clone().unwrap_or_else(|| format!("Capítulo {}", n + 1));
    let Some(s) = s else { return format!("{name}: sin empezar") };
    if s.skipped {
        return format!("{name}: saltado");
    }
    let read = if s.read { "leído".to_string() } else { format!("{} % leído", (r.0 * 100.0).round() as i64) };
    match s.concepts {
        0 => format!("{name}: {read}, sin ideas todavía"),
        n => format!("{name}: {read}, {n} ideas, {} consolidadas", s.at_top),
    }
}

impl ChapterMap {
    pub fn new(store: Rc<RefCell<Store>>, book_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let st = store.borrow();
        let book = st.book(&book_id).ok().flatten();
        let current = st
            .progress(&book_id)
            .ok()
            .flatten()
            .map_or(0, |p| p.chapter_index.max(0) as usize);
        let standing = st.chapter_standing(&book_id).unwrap_or_default();
        // A generated index names chapters better than the book's own.
        let mut generated: HashMap<usize, String> = HashMap::new();
        for e in st.outline(&book_id).unwrap_or_default() {
            generated.entry(e.chapter_index.max(0) as usize).or_insert(e.label);
        }
        drop(st);
        let title = book.as_ref().map(|b| b.title.clone()).unwrap_or_default();
        let path = book.map(|b| b.file_path).unwrap_or_default();
        // Every chapter is parsed to count its paragraphs: off the window's thread.
        let load = cx.spawn_in(window, async move |this, cx| {
            let shapes = cx
                .background_executor()
                .spawn(async move {
                    let Ok(epub) = bl_epub::Epub::open(&path) else { return Vec::new() };
                    let mut titles: HashMap<usize, String> = HashMap::new();
                    for t in &epub.toc {
                        titles.entry(t.chapter_index).or_insert_with(|| t.label.clone());
                    }
                    (0..epub.spine.len())
                        .map(|i| Shape {
                            blocks: epub.chapter(i).map_or(0, |c| bl_epub::blocks(&c.body).len() as i64),
                            title: generated.get(&i).or(titles.get(&i)).cloned(),
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |m, cx| {
                m.selected = m.current.min(shapes.len().saturating_sub(1));
                m.shapes = Some(shapes);
                m.scroll.scroll_to_item(m.selected);
                cx.notify();
            });
        });
        ChapterMap {
            focus,
            book_id,
            title,
            current,
            shapes: None,
            standing,
            selected: current,
            scroll: gpui::ScrollHandle::new(),
            _load: Some(load),
        }
    }

    fn count(&self) -> usize {
        self.shapes.as_ref().map_or(0, Vec::len)
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let n = self.count() as isize;
        if n > 0 {
            self.selected = (self.selected as isize + delta).clamp(0, n - 1) as usize;
            self.scroll.scroll_to_item(self.selected);
            cx.notify();
        }
    }

    /// Nodes in a row at this window width, for ↑ ↓.
    fn columns(window: &Window) -> isize {
        let w = f32::from(window.viewport_size().width) - 2.0 * 48.0;
        ((w + GAP) / (NODE_W + GAP)).floor().max(1.0) as isize
    }

    #[cfg(test)]
    pub fn selected(&self) -> usize {
        self.selected
    }

    #[cfg(test)]
    pub fn loaded(&self) -> bool {
        self.shapes.is_some()
    }
}

/// Three concentric rings: a full track and the arc that is done, outermost
/// first, starting at twelve o'clock.
fn ring_canvas(fracs: [f32; 3], size: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let stroke = (size / 12.0).max(2.0);
            let gap = (size / 24.0).max(1.5);
            let centre = bounds.origin + point(px(size / 2.0), px(size / 2.0));
            for (k, (frac, colour)) in fracs.iter().zip([look().accent, look().ideas, look().done]).enumerate() {
                let radius = size / 2.0 - stroke / 2.0 - k as f32 * (stroke + gap);
                if radius <= stroke {
                    continue;
                }
                let arc = |from: f32, to: f32| {
                    let steps = ((to - from) * 72.0).ceil().max(1.0) as usize;
                    let mut p = PathBuilder::stroke(px(stroke));
                    for i in 0..=steps {
                        let a = (from + (to - from) * i as f32 / steps as f32) * std::f32::consts::TAU
                            - std::f32::consts::FRAC_PI_2;
                        let at = centre + point(px(radius * a.cos()), px(radius * a.sin()));
                        if i == 0 { p.move_to(at) } else { p.line_to(at) }
                    }
                    p.build().ok()
                };
                if let Some(track) = arc(0.0, 1.0) {
                    window.paint_path(track, look().track);
                }
                let f = frac.clamp(0.0, 1.0);
                if f > 0.005
                    && let Some(done) = arc(0.0, f)
                {
                    window.paint_path(done, colour);
                }
            }
        },
    )
    .w(px(size))
    .h(px(size))
}

impl Render for ChapterMap {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cols = Self::columns(window);
        let shapes = self.shapes.clone().unwrap_or_default();
        let most = self.standing.values().map(|s| s.concepts).max().unwrap_or(0);
        let nodes = shapes.iter().enumerate().map(|(i, shape)| {
            let s = self.standing.get(&(i as i64));
            let r = rings(shape, s, most);
            let skipped = s.is_some_and(|s| s.skipped);
            let selected = i == self.selected;
            let book = self.book_id.clone();
            div()
                .id(("chapter", i))
                .w(px(NODE_W))
                .p(look().sp(10.0))
                .rounded(look().r(8.0))
                .bg(look().card)
                .border_2()
                .border_color(if selected { look().accent } else { look().card })
                .when(skipped, |d| d.opacity(0.4))
                .flex()
                .flex_col()
                .items_center()
                .gap(look().sp(6.0))
                .cursor_pointer()
                .tooltip(crate::tooltip::tip(sentence(i, shape, s, r)))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenChapter(book.clone(), i))))
                .child(ring_canvas([r.0, r.1, r.2], 56.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(look().sp(6.0))
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        // Where the reader is: a marker, not a ring.
                        .when(i == self.current, |d| {
                            d.child(div().w(px(7.0)).h(px(7.0)).rounded_full().bg(look().accent))
                        })
                        .child(format!("{}", i + 1))
                        .when(s.is_some_and(|s| s.read), |d| d.child(div().text_color(look().done).child("✓"))),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(32.0))
                        .text_size(look().fs(12.0))
                        .line_height(look().fs(16.0))
                        .text_center()
                        .text_color(look().text)
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(SharedString::from(shape.title.clone().unwrap_or_default())),
                )
        });
        let legend = |colour: gpui::Rgba, label: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(look().sp(6.0))
                .child(div().w(px(10.0)).h(px(10.0)).rounded_full().bg(colour))
                .child(label)
        };
        div()
            .key_context("ChapterMap")
            .track_focus(&self.focus)
            .on_action(cx.listener(|m, _: &MapNext, _, cx| m.step(1, cx)))
            .on_action(cx.listener(|m, _: &MapPrevious, _, cx| m.step(-1, cx)))
            .on_action(cx.listener(move |m, _: &MapDown, _, cx| m.step(cols, cx)))
            .on_action(cx.listener(move |m, _: &MapUp, _, cx| m.step(-cols, cx)))
            .on_action(cx.listener(|m, _: &MapOpen, _, cx| {
                if m.count() > 0 {
                    cx.emit(OpenChapter(m.book_id.clone(), m.selected));
                }
            }))
            .on_action(cx.listener(|_, _: &MapClose, _, cx| cx.emit(MapClosed)))
            .size_full()
            .bg(look().page)
            .child(
                div()
                    .size_full()
                    .px(look().sp(48.0))
                    .pt(look().sp(32.0))
                    .flex()
                    .flex_col()
                    .gap(look().sp(18.0))
                    .child(div().text_size(look().fs(13.0)).text_color(look().muted).child("Mapa de capítulos"))
                    .child(div().text_size(look().fs(28.0)).text_color(look().text).child(SharedString::from(self.title.clone())))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(look().sp(20.0))
                            .text_size(look().fs(12.0))
                            .text_color(look().muted)
                            .child(legend(look().accent, "leído"))
                            .child(legend(look().ideas, "ideas que dio"))
                            .child(legend(look().done, "ideas consolidadas"))
                            .child("← → ↑ ↓ elegir · Enter leer ahí · Esc volver"),
                    )
                    .when(self.shapes.is_none(), |d| {
                        d.child(div().text_size(look().fs(13.0)).text_color(look().muted).child("Leyendo los capítulos…"))
                    })
                    // The nodes scroll on their own, so the chosen one can be
                    // brought into view.
                    .child(
                        div()
                            .id("map-scroll")
                            .track_scroll(&self.scroll)
                            .flex_1()
                            .min_h(px(0.0))
                            .overflow_y_scroll()
                            .pb(look().sp(32.0))
                            .flex()
                            .flex_wrap()
                            .content_start()
                            .gap(px(GAP))
                            .children(nodes),
                    ),
            )
    }
}
