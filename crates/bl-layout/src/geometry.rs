//! Where text is on the page: the rectangles a range of a paragraph covers,
//! and the page it starts on. What the voice uses to light the sentence it is
//! reading, and what highlights and "back to the paragraph" will use.
//!
//! Ranges are in the **anchor's text** (v1's `renderedText`, the text sentences
//! and stored offsets are measured against), and are mapped onto the boxes that
//! draw it through each box's `anchor_offsets`.

use std::ops::Range;

use parley::{Affinity, Cursor, Selection};

use crate::{BlockBox, ChapterLayout};

/// A rectangle on one page, in page coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageRect {
    pub page: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl BlockBox {
    /// The part of `range` (anchor-text bytes) this box draws, in box-text
    /// bytes, or `None` if it draws none of it.
    pub fn from_anchor(&self, range: &Range<usize>) -> Option<Range<usize>> {
        let mut out: Option<Range<usize>> = None;
        for (k, &(b, a)) in self.anchor_offsets.iter().enumerate() {
            let b_end = self.anchor_offsets.get(k + 1).map_or(self.text.len(), |n| n.0);
            // Bytes of this segment that exist in the anchor text (a trailing
            // inserted line break does not).
            let shown = self.text[b..b_end].trim_end_matches('\u{2028}').len();
            let (seg_a, seg_a_end) = (a, a + shown);
            let lo = range.start.max(seg_a);
            let hi = range.end.min(seg_a_end);
            if lo < hi {
                let r = (b + lo - seg_a)..(b + hi - seg_a);
                out = Some(match out {
                    Some(o) => o.start.min(r.start)..o.end.max(r.end),
                    None => r,
                });
            }
        }
        out
    }
}

impl ChapterLayout {
    /// Rectangles covering `range` of `anchor`'s text, page by page.
    pub fn anchor_rects(&self, anchor: &str, range: &Range<usize>) -> Vec<PageRect> {
        let mut out = Vec::new();
        for (index, block) in self.blocks.iter().enumerate() {
            if block.anchor.as_deref() != Some(anchor) {
                continue;
            }
            let Some(r) = block.from_anchor(range) else { continue };
            let selection = Selection::new(
                Cursor::from_byte_index(&block.layout, r.start, Affinity::Downstream),
                Cursor::from_byte_index(&block.layout, r.end, Affinity::Upstream),
            );
            for (bbox, line) in selection.geometry(&block.layout) {
                if let Some((page, top)) = self.line_position(index, line) {
                    let Some(l) = block.layout.get(line) else { continue };
                    let origin_y = top - l.metrics().block_min_coord;
                    out.push(PageRect {
                        page,
                        x: block.x + bbox.x0 as f32,
                        y: origin_y + bbox.y0 as f32,
                        width: (bbox.x1 - bbox.x0) as f32,
                        height: (bbox.y1 - bbox.y0) as f32,
                    });
                }
            }
        }
        out
    }

    /// The first page that shows any of `range` of `anchor`'s text.
    pub fn page_of_range(&self, anchor: &str, range: &Range<usize>) -> Option<usize> {
        self.anchor_rects(anchor, range).first().map(|r| r.page)
    }

    /// Page and top of line `line` of block `block`.
    fn line_position(&self, block: usize, line: usize) -> Option<(usize, f32)> {
        self.pages.iter().enumerate().find_map(|(p, page)| {
            page.lines
                .iter()
                .find(|l| l.block == block && l.line == line)
                .map(|l| (p, l.top))
        })
    }
}
