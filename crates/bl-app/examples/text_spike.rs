//! M0 spike 1: a paragraph laid out by parley, painted glyph by glyph in gpui,
//! with the word under the mouse found from parley's own geometry.
//!
//! The question it answers: can our own layout reach the screen through gpui
//! as sharply as gpui's own text? Both sides load the very same font files, so
//! a glyph id from parley names the same glyph in gpui's rasteriser.
//!
//! Run: `cargo run -p bl-app --example text_spike --release`

use std::{cell::Cell, collections::HashMap, rc::Rc, sync::Arc, time::Instant};

use gpui::{
    App, Bounds, Context, Font, FontStyle as GpuiStyle, FontWeight as GpuiWeight, GlyphId,
    MouseMoveEvent, Pixels, SharedString, Window, WindowBounds, WindowOptions, canvas, div, fill,
    font, point, prelude::*, px, rgb, size,
};
use gpui_platform::application;
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontStyle, FontWeight, Layout,
    LayoutContext, LineHeight, PositionedLayoutItem, Selection, StyleProperty,
    fontique::{Blob, Collection, CollectionOptions},
};

const FAMILY: &str = "Georgia";
const FONT_DIR: &str = "/System/Library/Fonts/Supplemental";
/// File, weight, italic. Every face the paragraph can ask for.
const FACES: [(&str, f32, bool); 4] = [
    ("Georgia.ttf", 400.0, false),
    ("Georgia Bold.ttf", 700.0, false),
    ("Georgia Italic.ttf", 400.0, true),
    ("Georgia Bold Italic.ttf", 700.0, true),
];

const FONT_SIZE: f32 = 22.0;
const LINE_HEIGHT: f32 = 1.48;
const MEASURE_PX: f32 = 640.0;
const MARGIN: f32 = 48.0;

const TEXT: &str = "La memoria no guarda lo que leemos: guarda lo que \
recuperamos. Por eso un capítulo leído de corrido se desvanece en pocos días, \
mientras que una idea que hemos tenido que buscar dentro de nosotros, aunque \
fuera con esfuerzo y a medias, vuelve con más facilidad la próxima vez. \
La pregunta llega después de la lectura y no antes, porque el esfuerzo de \
recordar es precisamente lo que fija el recuerdo. Una página bien maquetada \
— con su medida cómoda, su interlineado generoso y sus cursivas y negritas \
donde el autor las puso — no es un adorno: es lo que deja que la atención se \
quede en el texto y no en la forma.";

/// One glyph, ready to paint. Positions are logical pixels from the paragraph's
/// top-left corner; gpui applies the display scale itself.
#[derive(Clone, Copy)]
struct PlacedGlyph {
    face: usize,
    id: u32,
    x: f32,
    y: f32,
    size: f32,
}

struct TextSpike {
    layout: Layout<()>,
    glyphs: Arc<Vec<PlacedGlyph>>,
    /// Where the paragraph was painted last frame, for hit-testing.
    origin: Rc<Cell<gpui::Point<Pixels>>>,
    hovered: Option<std::ops::Range<usize>>,
    layout_ms: f64,
}

impl TextSpike {
    fn new() -> Self {
        let started = Instant::now();

        // A collection with no system fonts: parley sees only the files we hand
        // it, so every run's font is one we can name for gpui.
        let mut font_cx = FontContext {
            collection: Collection::new(CollectionOptions {
                system_fonts: false,
                ..Default::default()
            }),
            source_cache: Default::default(),
        };
        let mut blob_to_face = HashMap::new();
        for (index, (file, _, _)) in FACES.iter().enumerate() {
            let bytes = std::fs::read(format!("{FONT_DIR}/{file}"))
                .unwrap_or_else(|e| panic!("reading {file}: {e}"));
            let blob = Blob::new(Arc::new(bytes));
            blob_to_face.insert(blob.id(), index);
            font_cx.collection.register_fonts(blob, None);
        }

        let mut layout_cx: LayoutContext<()> = LayoutContext::new();
        let mut builder = layout_cx.ranged_builder(&mut font_cx, TEXT, 1.0, true);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named(FAMILY)));
        builder.push_default(StyleProperty::FontSize(FONT_SIZE));
        builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
            LINE_HEIGHT,
        )));
        // Italic and bold where a book would put them, to prove face switching.
        if let Some(start) = TEXT.find("recuperamos") {
            builder.push(
                StyleProperty::FontStyle(FontStyle::Italic),
                start..start + "recuperamos".len(),
            );
        }
        if let Some(start) = TEXT.find("después") {
            builder.push(
                StyleProperty::FontWeight(FontWeight::BOLD),
                start..start + "después de la lectura".len(),
            );
        }
        if let Some(start) = TEXT.find("su medida") {
            let end = TEXT.find("autor las puso").map_or(start, |e| e + "autor las puso".len());
            builder.push(StyleProperty::FontStyle(FontStyle::Italic), start..end);
        }
        let mut layout = builder.build(TEXT);
        layout.set_alignment(Alignment::Justify, AlignmentOptions::default());
        layout.break_all_lines(Some(MEASURE_PX));

        let mut glyphs = Vec::new();
        for line in layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let font_data = run.run().font();
                let face = *blob_to_face
                    .get(&font_data.data.id())
                    .expect("parley picked a font we did not register");
                let font_size = run.run().font_size();
                for g in run.positioned_glyphs() {
                    glyphs.push(PlacedGlyph {
                        face,
                        id: g.id,
                        x: g.x,
                        y: g.y,
                        size: font_size,
                    });
                }
            }
        }

        let layout_ms = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "layout: {layout_ms:.2} ms, {} glyphs, {} lines",
            glyphs.len(),
            layout.len()
        );
        Self {
            layout,
            glyphs: Arc::new(glyphs),
            origin: Rc::new(Cell::new(point(px(0.), px(0.)))),
            hovered: None,
            layout_ms,
        }
    }

    /// The word around a byte index: letters, digits and apostrophes.
    fn word_at(&self, index: usize) -> Option<std::ops::Range<usize>> {
        let is_word = |c: char| c.is_alphanumeric() || c == '\'' || c == '’';
        let at = TEXT[index..].chars().next()?;
        if !is_word(at) {
            return None;
        }
        let start = TEXT[..index]
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_word(*c))
            .last()
            .map_or(index, |(i, _)| i);
        let end = TEXT[index..]
            .char_indices()
            .find(|(_, c)| !is_word(*c))
            .map_or(TEXT.len(), |(i, _)| index + i);
        Some(start..end)
    }

    fn on_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let origin = self.origin.get();
        let x = f32::from(event.position.x - origin.x);
        let y = f32::from(event.position.y - origin.y);
        let inside = x >= 0.0 && y >= 0.0 && x <= MEASURE_PX && y <= self.layout.height();
        let hovered = if inside {
            let (cluster, _) = parley::Cluster::from_point(&self.layout, x, y)
                .map_or((None, ()), |(c, _)| (Some(c), ()));
            cluster.and_then(|c| self.word_at(c.text_range().start))
        } else {
            None
        };
        if hovered != self.hovered {
            self.hovered = hovered;
            cx.notify();
        }
    }
}

impl Render for TextSpike {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let glyphs = self.glyphs.clone();
        let origin = self.origin.clone();
        let highlight: Vec<(f32, f32, f32, f32)> = self
            .hovered
            .clone()
            .map(|range| {
                let selection = Selection::new(
                    parley::Cursor::from_byte_index(
                        &self.layout,
                        range.start,
                        parley::Affinity::Downstream,
                    ),
                    parley::Cursor::from_byte_index(
                        &self.layout,
                        range.end,
                        parley::Affinity::Upstream,
                    ),
                );
                selection
                    .geometry(&self.layout)
                    .into_iter()
                    .map(|(b, _)| (b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32))
                    .collect()
            })
            .unwrap_or_default();

        let word: SharedString = self
            .hovered
            .clone()
            .map_or_else(|| "—".into(), |r| TEXT[r].to_string().into());
        let status = format!(
            "parley + gpui · Georgia {FONT_SIZE}px · layout {:.2} ms · {} glyphs · word: {word}",
            self.layout_ms,
            glyphs.len()
        );
        let paragraph_height = self.layout.height();

        div()
            .size_full()
            .bg(rgb(0x1b1b1d))
            .flex()
            .flex_col()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.on_move(event, cx);
            }))
            .child(
                canvas(
                    move |bounds, _, _| bounds,
                    move |bounds: Bounds<Pixels>, _, window, cx| {
                        let top_left = bounds.origin + point(px(MARGIN), px(MARGIN));
                        origin.set(top_left);

                        for (x0, y0, x1, y1) in &highlight {
                            window.paint_quad(fill(
                                Bounds::new(
                                    top_left + point(px(*x0), px(*y0)),
                                    size(px(x1 - x0), px(y1 - y0)),
                                ),
                                rgb(0x3a4a6b),
                            ));
                        }

                        let text = window.text_system().clone();
                        let font_ids: Vec<_> = FACES
                            .iter()
                            .map(|(_, weight, italic)| {
                                let mut f: Font = font(FAMILY);
                                f.weight = GpuiWeight(*weight);
                                f.style = if *italic {
                                    GpuiStyle::Italic
                                } else {
                                    GpuiStyle::Normal
                                };
                                text.resolve_font(&f)
                            })
                            .collect();
                        let ink = rgb(0xe8e4da).into();
                        for g in glyphs.iter() {
                            let _ = window.paint_glyph(
                                top_left + point(px(g.x), px(g.y)),
                                font_ids[g.face],
                                GlyphId(g.id),
                                px(g.size),
                                ink,
                            );
                        }
                        let _ = cx;
                    },
                )
                .w(px(MEASURE_PX + 2.0 * MARGIN))
                .h(px(paragraph_height + 2.0 * MARGIN)),
            )
            // gpui's own text, same family and size, as the yardstick.
            .child(
                div()
                    .px(px(MARGIN))
                    .w(px(MEASURE_PX + 2.0 * MARGIN))
                    .font_family(FAMILY)
                    .text_size(px(FONT_SIZE))
                    .line_height(px(FONT_SIZE * LINE_HEIGHT))
                    .text_color(rgb(0xe8e4da))
                    .child("Referencia (texto de gpui): La memoria no guarda lo que leemos."),
            )
            .child(
                div()
                    .px(px(MARGIN))
                    .py(px(16.))
                    .text_size(px(13.))
                    .text_color(rgb(0x9a968d))
                    .child(status),
            )
    }
}

fn main() {
    application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(780.), px(700.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(|_| TextSpike::new()),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
