//! Where text is on the page: the rectangles a range of a paragraph covers,
//! and the page it starts on. What the voice uses to light the sentence it is
//! reading, and what highlights and "back to the paragraph" will use.
//!
//! Ranges are in the **anchor's text** (v1's `renderedText`, the text sentences
//! and stored offsets are measured against), and are mapped onto the boxes that
//! draw it through each box's `anchor_offsets`.

use std::ops::Range;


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
        from_anchor(&self.anchor_offsets, &self.text, range)
    }
}

/// [`BlockBox::from_anchor`] before the box is built: `offsets` as in
/// `BlockBox::anchor_offsets`, `text` the box's text.
pub(crate) fn from_anchor(offsets: &[(usize, usize)], text: &str, range: &Range<usize>) -> Option<Range<usize>> {
    let mut out: Option<Range<usize>> = None;
    for (k, &(b, a)) in offsets.iter().enumerate() {
        let b_end = offsets.get(k + 1).map_or(text.len(), |n| n.0);
        // Bytes of this segment that exist in the anchor text (a trailing
        // inserted line break does not).
        let shown = text[b..b_end].trim_end_matches('\u{2028}').len();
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

impl ChapterLayout {
    /// Rectangles covering `range` of `anchor`'s text, page by page.
    pub fn anchor_rects(&self, anchor: &str, range: &Range<usize>) -> Vec<PageRect> {
        let mut out = Vec::new();
        for (index, block) in self.blocks.iter().enumerate() {
            if block.anchor.as_deref() != Some(anchor) {
                continue;
            }
            let Some(r) = block.from_anchor(range) else { continue };
            // Cluster by cluster on every line, not parley's
            // `Selection::geometry`: for the lines between the first and the
            // last it takes the line's advance, which leaves out the space
            // justification adds, so it stops short of the words.
            for (line, l) in block.layout.lines().enumerate() {
                let text = l.text_range();
                if text.end <= r.start || text.start >= r.end {
                    continue;
                }
                let Some((page, top)) = self.line_position(index, line) else { continue };
                let m = l.metrics();
                let y0 = m.block_min_coord.min(m.content_block_min_coord);
                let y1 = m.block_max_coord.max(m.content_block_max_coord);
                let y = top - m.block_min_coord + y0;
                let mut push = |x0: f32, x1: f32| {
                    out.push(PageRect { page, x: block.x + x0, y, width: x1 - x0, height: y1 - y0 });
                };
                let mut x = m.offset + m.inline_min_coord;
                let mut lit: Option<f32> = None;
                for run in l.runs() {
                    for c in run.visual_clusters() {
                        match (r.contains(&c.text_range().start), lit) {
                            (true, None) => lit = Some(x),
                            (false, Some(x0)) => {
                                push(x0, x);
                                lit = None;
                            }
                            _ => {}
                        }
                        x += c.advance();
                    }
                }
                if let Some(x0) = lit {
                    push(x0, x);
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
