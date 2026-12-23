//! Boxes and the tall column: every block box's text laid out in lines, and
//! every line, image and rule stacked top to bottom with CSS margins (adjacent
//! vertical margins collapse), borders and padding.

use std::collections::HashMap;
use std::ops::Range;

use bl_epub::{
    anchors::{blocks_with_elements, rendered_text},
    css::{
        StyledElement, StyledNode,
        style::{BreakAfter, Display, Length, Style, TextAlign, TextTransform, VerticalAlign},
    },
    xml::Element,
};
use parley::{
    Alignment, AlignmentOptions, FontFamily, FontStyle, FontWeight, IndentOptions, LineHeight,
    StyleProperty, WhiteSpaceCollapse,
};

use crate::{BlockBox, Brush, ImageSizes, Layouter, PageSize};

/// U+2028 LINE SEPARATOR: a mandatory break that survives white-space
/// collapsing, used for `<br>`.
const LINE_BREAK: char = '\u{2028}';

#[derive(Debug, Clone, PartialEq)]
pub enum ColumnItem {
    Line {
        block: usize,
        line: usize,
        top: f32,
        height: f32,
        text: Range<usize>,
    },
    Image {
        src: String,
        x: f32,
        top: f32,
        width: f32,
        height: f32,
    },
    Rule {
        x: f32,
        top: f32,
        width: f32,
    },
}

impl ColumnItem {
    pub fn top(&self) -> f32 {
        match self {
            ColumnItem::Line { top, .. }
            | ColumnItem::Image { top, .. }
            | ColumnItem::Rule { top, .. } => *top,
        }
    }

    pub fn bottom(&self) -> f32 {
        match self {
            ColumnItem::Line { top, height, .. } => top + height,
            ColumnItem::Image { top, height, .. } => top + height,
            ColumnItem::Rule { top, .. } => top + 1.0,
        }
    }
}

/// Everything laid out in one infinitely tall column.
pub struct Column {
    pub blocks: Vec<BlockBox>,
    pub items: Vec<ColumnItem>,
}

/// Collapsing vertical margins: the largest positive and the most negative
/// margin seen since the last content.
#[derive(Default)]
struct Margins {
    pos: f32,
    neg: f32,
}

impl Margins {
    fn add(&mut self, m: f32) {
        if m >= 0.0 {
            self.pos = self.pos.max(m);
        } else {
            self.neg = self.neg.min(m);
        }
    }
    fn take(&mut self) -> f32 {
        let total = self.pos + self.neg;
        *self = Margins::default();
        total
    }
}

struct Flow<'l, 'i> {
    layouter: &'l mut Layouter,
    page: PageSize,
    images: ImageSizes<'i>,
    anchors: HashMap<*const Element, String>,
    blocks: Vec<BlockBox>,
    items: Vec<ColumnItem>,
    y: f32,
    margins: Margins,
    /// The marker the next inline box should carry (set by a list item).
    marker: Option<String>,
    /// Inside one of v1's leaf blocks: its anchor, and how many bytes of its
    /// text the boxes laid out so far have consumed.
    anchor: Option<(String, usize)>,
}

pub fn flow(
    layouter: &mut Layouter,
    body: &StyledElement<'_>,
    page: PageSize,
    images: ImageSizes<'_>,
) -> Column {
    let anchors = blocks_with_elements(body.element)
        .into_iter()
        .map(|(el, b)| (el as *const Element, b.anchor_id))
        .collect();
    let mut f = Flow {
        layouter,
        page,
        images,
        anchors,
        blocks: Vec::new(),
        items: Vec::new(),
        y: 0.0,
        margins: Margins::default(),
        marker: None,
        anchor: None,
    };
    f.container(body, 0.0, page.width, &[], None);
    Column {
        blocks: f.blocks,
        items: f.items,
    }
}

fn resolve(l: Length, of: f32) -> f32 {
    match l {
        Length::Px(px) => px,
        Length::Percent(p) => of * p / 100.0,
        Length::Auto => 0.0,
    }
}

/// A child that starts its own box. `<br>` never does, whatever a book's CSS
/// says (`br { display: block }` is common in Calibre output): browsers treat
/// it as a line break regardless, and so did v1.
fn is_block_level(n: &StyledNode<'_>) -> bool {
    matches!(
        n,
        StyledNode::Element(e) if matches!(e.style.display, Display::Block | Display::ListItem)
            && e.element.local_name() != "br"
    )
}

/// The image an `<img>` or an `<svg>` wrapping an `<image>` shows.
fn image_src(e: &Element) -> Option<String> {
    match e.local_name() {
        "img" => e.attr("src").map(String::from),
        "svg" => e
            .find(&|d| d.local_name() == "image")
            .and_then(|i| i.attr("xlink:href").or_else(|| i.attr("href")))
            .map(String::from),
        _ => None,
    }
}

impl Flow<'_, '_> {
    fn flush_margins(&mut self) {
        self.y += self.margins.take();
    }

    /// A block-level element: margins, border, padding, then its content.
    fn container(
        &mut self,
        el: &StyledElement<'_>,
        x: f32,
        width: f32,
        rules: &[f32],
        marker: Option<String>,
    ) {
        let s = &el.style;
        // Entering a leaf block: every box laid out inside it — usually one,
        // more when its CSS makes an <img> or a <span> a block — carries its
        // anchor, with an offset into its text.
        let owns_anchor = self.anchor.is_none()
            && match self.anchors.get(&(el.element as *const Element)) {
                Some(a) => {
                    self.anchor = Some((a.clone(), 0));
                    true
                }
                None => false,
            };
        let [mt, mr, mb, ml] = s.margin.map(|m| resolve(m, width));
        let [pt, pr, pb, pl] = s.padding.map(|p| resolve(p, width));
        let [bt, br, bb, bl] = s.border;

        let mut content_w = (width - ml - mr - bl - br - pl - pr).max(0.0);
        let mut content_x = x + ml + bl + pl;
        if let Length::Px(_) | Length::Percent(_) = s.width {
            let w = resolve(s.width, width).min(content_w);
            // Auto horizontal margins centre a box with a width.
            if s.margin[1] == Length::Auto && s.margin[3] == Length::Auto {
                content_x = x + (width - w) / 2.0;
            }
            content_w = w;
        }

        self.margins.add(mt);
        if bt > 0.0 || pt > 0.0 {
            self.flush_margins();
            self.y += bt + pt;
        }

        let mut rules = rules.to_vec();
        if bl > 0.0 {
            rules.push(x + ml);
        }
        if marker.is_some() {
            self.marker = marker;
        }
        let keep = s.break_after == BreakAfter::Avoid;

        if let Some(src) = image_src(el.element) {
            self.image(&src, s, x, width);
        } else if el.element.local_name() == "hr" {
            self.flush_margins();
            let w = if matches!(s.width, Length::Auto) {
                width
            } else {
                resolve(s.width, width)
            };
            self.items.push(ColumnItem::Rule {
                x: x + (width - w) / 2.0,
                top: self.y,
                width: w,
            });
            self.y += 1.0;
        } else if el.children.iter().any(is_block_level) {
            // Mixed content: runs of inline content become anonymous boxes.
            let mut run: Vec<&StyledNode<'_>> = Vec::new();
            let mut ordinal = start_number(el);
            for child in &el.children {
                if is_block_level(child) {
                    self.inline_run(&run, s, content_x, content_w, &rules, keep);
                    run.clear();
                    if let StyledNode::Element(c) = child {
                        let marker = (c.style.display == Display::ListItem).then(|| {
                            let m = list_marker(el, ordinal);
                            ordinal += 1;
                            m
                        });
                        self.container(c, content_x, content_w, &rules, marker);
                    }
                } else {
                    run.push(child);
                }
            }
            self.inline_run(&run, s, content_x, content_w, &rules, keep);
        } else {
            let run: Vec<&StyledNode<'_>> = el.children.iter().collect();
            self.inline_run(&run, s, content_x, content_w, &rules, keep);
        }
        if owns_anchor {
            self.anchor = None;
        }

        if bb > 0.0 || pb > 0.0 {
            self.flush_margins();
            self.y += pb + bb;
        }
        self.margins.add(mb);
    }

    fn image(&mut self, src: &str, s: &Style, x: f32, width: f32) {
        let (iw, ih) = (self.images)(src).unwrap_or((width, width * 0.6));
        if iw <= 0.0 || ih <= 0.0 {
            return;
        }
        // v1: max-width 100%, max-height the page less 3.6em.
        let max_h = (self.page.height - 3.6 * s.font_size).max(self.page.height * 0.5);
        let scale = (width / iw).min(max_h / ih).min(1.0);
        let (w, h) = (iw * scale, ih * scale);
        self.flush_margins();
        self.items.push(ColumnItem::Image {
            src: src.to_string(),
            x: x + (width - w) / 2.0,
            top: self.y,
            width: w,
            height: h,
        });
        self.y += h;
    }

    /// Lays out a run of inline content as one box of lines.
    fn inline_run(
        &mut self,
        nodes: &[&StyledNode<'_>],
        block: &Style,
        x: f32,
        width: f32,
        rules: &[f32],
        keep_with_next: bool,
    ) {
        let mut c = Collector {
            text: String::new(),
            spans: Vec::new(),
            offsets: Vec::new(),
            pos: self.anchor.as_ref().map_or(0, |(_, p)| *p),
        };
        for n in nodes {
            c.collect(n, block);
        }
        let Collector {
            text,
            spans,
            offsets,
            pos,
        } = c;
        let anchor = self.anchor.as_mut().map(|(id, p)| {
            *p = pos;
            id.clone()
        });
        if text.chars().all(|c| c.is_whitespace() && c != '\u{a0}') && !text.contains(LINE_BREAK) {
            return;
        }

        // Hyphenate justified prose only (headings and centred lines never).
        let hyphens = match (&self.layouter.hyphenator, block.text_align) {
            (Some(h), TextAlign::Justify) if !block.preformatted => h.points(&text),
            _ => Vec::new(),
        };
        let breaks = crate::hyphenate::Override::new(&text, hyphens.clone());
        let decide = move |cx: parley::LineBreakContext| breaks.decide(cx.before, cx.after);

        let fonts = &mut self.layouter.fonts;
        let family = block.font_family.join(", ");
        let mut builder = self.layouter.scratch.ranged_builder(fonts, &text, 1.0, true);
        if !hyphens.is_empty() {
            builder.set_line_break_override(Some(&decide));
        }
        push_style(&mut builder, None, block, &family);
        builder.push_default(StyleProperty::WhiteSpaceCollapse(if block.preformatted {
            WhiteSpaceCollapse::Preserve
        } else {
            WhiteSpaceCollapse::Collapse
        }));
        for (range, style) in &spans {
            let fam = style.font_family.join(", ");
            push_style(&mut builder, Some(range.clone()), style, &fam);
        }
        // Entities last, so they win over the book's own styles.
        let offsets_now: Vec<(usize, usize)> = if offsets.is_empty() { vec![(0, 0)] } else { offsets.clone() };
        if let Some(marks) = anchor.as_ref().and_then(|a| self.layouter.marks.get(a)) {
            for (range, kind) in marks {
                if let Some(r) = crate::geometry::from_anchor(&offsets_now, &text, range)
                    && text.is_char_boundary(r.start)
                    && text.is_char_boundary(r.end)
                {
                    builder.push(StyleProperty::FontWeight(FontWeight::BOLD), r.clone());
                    builder.push(StyleProperty::Brush(Brush::Entity(*kind)), r);
                }
            }
        }
        let mut layout = builder.build(&text);
        layout.set_text_indent(resolve(block.text_indent, width), IndentOptions::default());
        layout.set_alignment(
            match block.text_align {
                TextAlign::Start | TextAlign::Left => Alignment::Left,
                TextAlign::Right => Alignment::Right,
                TextAlign::Center => Alignment::Center,
                TextAlign::Justify => Alignment::Justify,
            },
            AlignmentOptions::default(),
        );
        layout.break_all_lines(Some(width));

        let marker = self.marker.take().map(|m| {
            let mut b = self.layouter.scratch.ranged_builder(&mut self.layouter.fonts, &m, 1.0, true);
            push_style(&mut b, None, block, &family);
            let mut l = b.build(&m);
            l.break_all_lines(None);
            l
        });

        self.flush_margins();
        let index = self.blocks.len();
        for (i, line) in layout.lines().enumerate() {
            let m = line.metrics();
            self.items.push(ColumnItem::Line {
                block: index,
                line: i,
                top: self.y + m.block_min_coord,
                height: m.block_max_coord - m.block_min_coord,
                text: line.text_range(),
            });
        }
        self.y += layout.height();
        self.blocks.push(BlockBox {
            anchor,
            anchor_offsets: if offsets.is_empty() { vec![(0, 0)] } else { offsets },
            text,
            layout,
            x,
            marker,
            rules: rules.to_vec(),
            keep_with_next,
            hyphens,
        });
    }
}

/// Gathers a run's text and spans, and maps its bytes back to the anchor's text.
struct Collector {
    text: String,
    spans: Vec<(Range<usize>, Style)>,
    /// (byte in `text`, byte in the anchor text) where each segment starts.
    offsets: Vec<(usize, usize)>,
    /// Bytes of the anchor text consumed so far.
    pos: usize,
}

impl Collector {
    fn push_text(&mut self, t: &str) {
        let continues = self
            .offsets
            .last()
            .is_some_and(|(b, a)| self.text.len() - b == self.pos - a);
        if !continues {
            self.offsets.push((self.text.len(), self.pos));
        }
        self.text.push_str(t);
        self.pos += t.len();
    }

    fn collect(&mut self, n: &StyledNode<'_>, parent: &Style) {
        match n {
            StyledNode::Text(t) => {
                let shown = transform(t, parent.text_transform);
                self.push_text(&shown);
            }
            StyledNode::Element(e) => {
                let name = e.element.local_name();
                if name == "br" {
                    // Drawn, but not part of the anchor text: a new segment.
                    self.text.push(LINE_BREAK);
                    return;
                }
                if e.style.display == Display::None || name == "svg" || name == "img" {
                    // Not drawn, but its text (if any) is in the anchor text.
                    self.pos += rendered_text(e.element).len();
                    return;
                }
                let start = self.text.len();
                for c in &e.children {
                    self.collect(c, &e.style);
                }
                if self.text.len() > start {
                    self.spans.push((start..self.text.len(), e.style.clone()));
                }
            }
        }
    }
}

/// `text-transform`, only when it keeps byte lengths (so offsets stay exact).
fn transform(t: &str, tt: TextTransform) -> std::borrow::Cow<'_, str> {
    let out = match tt {
        TextTransform::None => return std::borrow::Cow::Borrowed(t),
        TextTransform::Uppercase => t.to_uppercase(),
        TextTransform::Lowercase => t.to_lowercase(),
        TextTransform::Capitalize => {
            let mut prev_space = true;
            t.chars()
                .map(|c| {
                    let up = if prev_space { c.to_uppercase().next().unwrap_or(c) } else { c };
                    prev_space = c.is_whitespace();
                    up
                })
                .collect()
        }
    };
    if out.len() == t.len() {
        std::borrow::Cow::Owned(out)
    } else {
        std::borrow::Cow::Borrowed(t)
    }
}

fn push_style(
    b: &mut parley::RangedBuilder<'_, Brush>,
    range: Option<Range<usize>>,
    s: &Style,
    family: &str,
) {
    let props = [
        StyleProperty::FontFamily(FontFamily::from(family)),
        StyleProperty::FontSize(s.font_size),
        StyleProperty::FontWeight(FontWeight::new(f32::from(s.font_weight))),
        StyleProperty::FontStyle(if s.italic {
            FontStyle::Italic
        } else {
            FontStyle::Normal
        }),
        StyleProperty::LineHeight(LineHeight::Absolute(s.line_height_px())),
        StyleProperty::LetterSpacing(s.letter_spacing),
        StyleProperty::Brush(s.ink.into()),
    ];
    for p in props {
        match &range {
            None => b.push_default(p),
            Some(r) => b.push(p, r.clone()),
        }
    }
    if s.vertical_align != VerticalAlign::Baseline
        && let Some(r) = &range
    {
        b.push(
            StyleProperty::VerticalAlign(match s.vertical_align {
                VerticalAlign::Sub => parley::VerticalAlign::SUB,
                _ => parley::VerticalAlign::SUPER,
            }),
            r.clone(),
        );
    }
}

/// `•` in an unordered list, `n.` in an ordered one (`list` is the parent).
fn list_marker(list: &StyledElement<'_>, ordinal: i64) -> String {
    if list.element.local_name() == "ol" {
        format!("{ordinal}.")
    } else {
        "•".to_string()
    }
}

/// An `<ol start="n">` counts from n; everything else from 1.
fn start_number(list: &StyledElement<'_>) -> i64 {
    list.element
        .attr("start")
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(1)
}
