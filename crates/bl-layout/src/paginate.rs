//! Cutting the tall column into pages.
//!
//! A page takes items while they fit. When one does not, the break goes before
//! it — then moves earlier, never later, for three reasons:
//!
//! - **Orphans:** a paragraph that would leave fewer than two lines at the
//!   bottom of the page starts on the next one instead.
//! - **Widows:** a paragraph that would carry fewer than two lines over to the
//!   next page gives it one more line from this one.
//! - **Headings:** a page never ends on a heading (`break-after: avoid`); the
//!   heading moves to the next page with what follows it.
//!
//! None of these may empty a page: if moving the break would leave nothing on
//! it, the break stays where the item stopped fitting. Margins that fall at a
//! break disappear, as in CSS: a page starts at its first item's top.

use crate::{
    Page, PageSize, PlacedImage, PlacedLine, PlacedRule,
    flow::{Column, ColumnItem},
};

const MIN_LINES: usize = 2;
/// Rounding slack: a line that overflows by less than this still fits.
const EPSILON: f32 = 0.5;

fn line_of(item: &ColumnItem) -> Option<(usize, usize)> {
    match item {
        ColumnItem::Line { block, line, .. } => Some((*block, *line)),
        _ => None,
    }
}

pub fn paginate(column: &Column, page: PageSize) -> Vec<Page> {
    let items = &column.items;
    let lines_in = |block: usize| column.blocks[block].layout.len();
    let mut pages = Vec::new();
    let mut start = 0;
    while start < items.len() {
        let page_top = items[start].top();
        // The first item that does not fit.
        let mut k = start;
        while k < items.len() && items[k].bottom() - page_top <= page.height + EPSILON {
            k += 1;
        }
        let mut brk = k;
        if k < items.len() {
            if let Some((block, line)) = line_of(&items[k]) {
                let first_of_block = k - line.min(k - start);
                let on_page = k - first_of_block;
                let carried = lines_in(block) - line;
                if line > 0 && on_page < MIN_LINES {
                    // Orphan: the paragraph starts on the next page.
                    brk = first_of_block;
                } else if line > 0 && carried < MIN_LINES && on_page > MIN_LINES {
                    // Widow: give the next page one more line.
                    brk = k - (MIN_LINES - carried);
                }
            }
            // Never end a page on a heading.
            while brk > start {
                let Some((block, line)) = line_of(&items[brk - 1]) else { break };
                if !column.blocks[block].keep_with_next {
                    break;
                }
                brk -= line + 1;
            }
            if brk <= start {
                // Moving the break would empty the page: keep what fits, or at
                // least the one item that cannot fit anywhere.
                brk = k.max(start + 1);
            }
        }
        pages.push(place(column, &items[start..brk], page_top));
        start = brk;
    }
    if pages.is_empty() {
        pages.push(Page::default());
    }
    pages
}

fn place(column: &Column, items: &[ColumnItem], page_top: f32) -> Page {
    let _ = column;
    let mut page = Page::default();
    for item in items {
        match item {
            ColumnItem::Line {
                block,
                line,
                top,
                height,
                text,
            } => page.lines.push(PlacedLine {
                block: *block,
                line: *line,
                top: top - page_top,
                height: *height,
                text: text.clone(),
            }),
            ColumnItem::Image {
                src,
                x,
                top,
                width,
                height,
            } => page.images.push(PlacedImage {
                src: src.clone(),
                x: *x,
                top: top - page_top,
                width: *width,
                height: *height,
            }),
            ColumnItem::Rule { x, top, width } => page.rules.push(PlacedRule {
                x: *x,
                top: top - page_top,
                width: *width,
            }),
        }
    }
    page
}
