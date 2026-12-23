//! EPUB layer 4: a styled chapter becomes pages.
//!
//! ```text
//! styled tree → boxes (block boxes, each with its inline text and spans)
//!             → each box's text laid out in lines by parley
//!             → lines and images stacked in one tall column (margins, padding)
//!             → the column cut into pages (widows, orphans, headings kept
//!               with what follows, images never split)
//! ```
//!
//! The text a box hands to parley is its text nodes concatenated, exactly as
//! v1's `renderedText` reads them; parley collapses white space the CSS way.
//! So a byte offset in a line *is* a byte offset in the block's anchor text,
//! with no table in between — which is what lets a highlight, a sentence the
//! voice is reading, or a "back to the paragraph" land on the right glyphs.

mod flow;
mod geometry;
mod hyphenate;
mod paginate;

use std::ops::Range;

use bl_epub::css::{StyledElement, style::Ink};
use parley::{FontContext, Layout, LayoutContext};

pub use flow::{Column, ColumnItem};
pub use geometry::PageRect;

/// Colour role of a run; the painter maps it to the theme.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Brush {
    #[default]
    Text,
    Muted,
    /// An entity the reader asked to see (`Layouter::marks`): its kind, which
    /// the painter maps to the kind's colour.
    Entity(u8),
}

impl From<Ink> for Brush {
    fn from(i: Ink) -> Self {
        match i {
            Ink::Text => Brush::Text,
            Ink::Muted => Brush::Muted,
        }
    }
}

/// The area text flows in, in logical px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    pub width: f32,
    pub height: f32,
}

/// A laid-out block box: its text, its parley layout, and the anchor of the
/// paragraph it draws (when it draws one of v1's leaf blocks).
pub struct BlockBox {
    pub anchor: Option<String>,
    /// Where this box's text sits in the anchor's text: `(byte in text, byte
    /// in anchor text)` at the start of each run of identical bytes. One entry
    /// `(0, 0)` when the box is the whole paragraph with no `<br>` in it.
    pub anchor_offsets: Vec<(usize, usize)>,
    /// The text parley laid out (the block's text nodes, concatenated).
    pub text: String,
    pub layout: Layout<Brush>,
    /// Left edge of the text, from the page's left edge.
    pub x: f32,
    /// List marker, shaped, drawn to the left of the first line.
    pub marker: Option<Layout<Brush>>,
    /// x of each left border to draw beside this box's lines (blockquotes).
    pub rules: Vec<f32>,
    /// A heading: a page must not end right after it.
    pub keep_with_next: bool,
    /// Byte positions in `text` where a word may be hyphenated, sorted. A line
    /// that ends at one of them gets a hyphen painted after it.
    pub hyphens: Vec<usize>,
}

impl BlockBox {
    /// Whether line `line` ends inside a word, at a hyphenation point.
    pub fn line_ends_hyphenated(&self, line: usize) -> bool {
        self.layout
            .get(line)
            .is_some_and(|l| self.hyphens.binary_search(&l.text_range().end).is_ok())
    }
}

/// One line of one box, placed on a page.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedLine {
    pub block: usize,
    pub line: usize,
    /// Top of the line box, from the page's top edge.
    pub top: f32,
    pub height: f32,
    /// Bytes of the block's text this line shows.
    pub text: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlacedImage {
    /// `src` (or `href`) as written in the chapter.
    pub src: String,
    pub x: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// A thin horizontal rule (`<hr>`).
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedRule {
    pub x: f32,
    pub top: f32,
    pub width: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub lines: Vec<PlacedLine>,
    pub images: Vec<PlacedImage>,
    pub rules: Vec<PlacedRule>,
}

pub struct ChapterLayout {
    pub page: PageSize,
    pub blocks: Vec<BlockBox>,
    pub pages: Vec<Page>,
}

impl BlockBox {
    /// The anchor-text byte a byte of this box's text corresponds to.
    pub fn to_anchor(&self, byte: usize) -> usize {
        let seg = self
            .anchor_offsets
            .iter()
            .rev()
            .find(|(b, _)| *b <= byte)
            .copied()
            .unwrap_or((0, 0));
        seg.1 + (byte - seg.0)
    }
}

impl ChapterLayout {
    /// The page that shows `anchor`, if any line of it is laid out.
    pub fn page_of_anchor(&self, anchor: &str) -> Option<usize> {
        self.pages.iter().position(|p| {
            p.lines
                .iter()
                .any(|l| self.blocks[l.block].anchor.as_deref() == Some(anchor))
        })
    }
}

/// Intrinsic size of an image, by its `src` as written in the chapter.
pub type ImageSizes<'a> = &'a dyn Fn(&str) -> Option<(f32, f32)>;

/// Long-lived shaping state: the font database and parley's scratch space.
pub struct Layouter {
    pub fonts: FontContext,
    /// Spans drawn bold in an entity's colour, by anchor: (bytes of the
    /// anchor's text, kind). Set before [`Layouter::layout`], for that chapter.
    pub marks: std::collections::HashMap<String, Vec<(Range<usize>, u8)>>,
    scratch: LayoutContext<Brush>,
    hyphenator: Option<hyphenate::Hyphenator>,
}

impl Default for Layouter {
    fn default() -> Self {
        Self::new()
    }
}

impl Layouter {
    pub fn new() -> Self {
        Layouter {
            fonts: FontContext::new(),
            marks: Default::default(),
            scratch: LayoutContext::new(),
            hyphenator: None,
        }
    }

    /// Hyphenates justified text by the patterns of `lang` (`es…` or `en…`;
    /// anything else, or `None`, turns hyphenation off).
    pub fn set_language(&mut self, lang: Option<&str>) {
        self.hyphenator = lang.and_then(hyphenate::Hyphenator::for_language);
    }

    /// A chapter with nothing in it (one blank page), for one that failed to load.
    pub fn layout_empty(&mut self, page: PageSize) -> ChapterLayout {
        ChapterLayout {
            page,
            blocks: Vec::new(),
            pages: vec![Page::default()],
        }
    }

    /// Lays out and paginates one styled chapter body.
    pub fn layout(
        &mut self,
        body: &StyledElement<'_>,
        page: PageSize,
        images: ImageSizes<'_>,
    ) -> ChapterLayout {
        let column = flow::flow(self, body, page, images);
        let pages = paginate::paginate(&column, page);
        ChapterLayout {
            page,
            blocks: column.blocks,
            pages,
        }
    }
}
