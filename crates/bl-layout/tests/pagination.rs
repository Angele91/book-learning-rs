//! The break rules, on chapters built so every line count is exact: each
//! paragraph is `n` short lines separated by `<br>`, lines are 30 px
//! (20 px type at 1.5), and pages hold four lines.

use bl_epub::{
    css::{Cascade, Origin, ReaderVars, parse},
    xml,
};
use bl_layout::{ChapterLayout, Layouter, PageSize};

const LINE: f32 = 30.0;

fn para(lines: usize) -> String {
    let words: Vec<String> = (0..lines).map(|i| format!("l{i}")).collect();
    format!("<p>{}</p>", words.join("<br/>"))
}

fn lay(body: &str, page_lines: f32) -> ChapterLayout {
    let root = xml::parse(&format!("<body>{body}</body>")).unwrap();
    let mut cascade = Cascade::new(&ReaderVars {
        font_size: 20.0,
        line_height: 1.5,
        ..ReaderVars::default()
    });
    // Headings without margins and at the paragraph's line height, so every
    // line is exactly LINE tall.
    cascade.add(
        &parse("h1 { margin: 0; line-height: 30px; font-size: 20px }"),
        Origin::Reader,
    );
    let styled = cascade.style(&root);
    Layouter::new().layout(
        &styled,
        PageSize {
            width: 600.0,
            height: page_lines * LINE,
        },
        &|_| None,
    )
}

/// Lines per page, as (block, line) pairs.
fn shape(l: &ChapterLayout) -> Vec<Vec<(usize, usize)>> {
    l.pages
        .iter()
        .map(|p| p.lines.iter().map(|x| (x.block, x.line)).collect())
        .collect()
}

#[test]
fn lines_are_the_expected_height() {
    let l = lay(&para(3), 4.0);
    for line in &l.pages[0].lines {
        assert!((line.height - LINE).abs() < 0.01, "{}", line.height);
    }
}

#[test]
fn a_paragraph_that_would_leave_one_line_starts_on_the_next_page() {
    // 3 lines, then 4: one line of the second would be an orphan.
    let pages = shape(&lay(&format!("{}{}", para(3), para(4)), 4.0));
    assert_eq!(pages[0].len(), 3, "{pages:?}");
    assert_eq!(pages[1], vec![(1, 0), (1, 1), (1, 2), (1, 3)]);
}

#[test]
fn a_paragraph_never_carries_one_line_alone_to_the_next_page() {
    // 5 lines on 4-line pages: 4 + 1 would leave a widow; 3 + 2 does not.
    let pages = shape(&lay(&para(5), 4.0));
    assert_eq!(pages.iter().map(Vec::len).collect::<Vec<_>>(), vec![3, 2]);
}

#[test]
fn a_page_never_ends_on_a_heading() {
    // 3 lines fill the page but one; the heading would be the last line.
    let pages = shape(&lay(&format!("{}<h1>T</h1>{}", para(3), para(3)), 4.0));
    assert_eq!(pages[0].len(), 3, "{pages:?}");
    assert_eq!(pages[1][0], (1, 0), "the heading opens the next page");
}

#[test]
fn rules_never_empty_a_page() {
    // A heading followed by a paragraph that cannot fit with it: the heading
    // stays (moving it would leave the first page empty).
    let pages = shape(&lay(&format!("<h1>T</h1>{}", para(6)), 4.0));
    assert!(!pages[0].is_empty());
    let total: usize = pages.iter().map(Vec::len).sum();
    assert_eq!(total, 7);
}

#[test]
fn every_page_fits_and_the_text_is_all_there() {
    let body: String = (1..12).map(para).collect();
    let l = lay(&body, 5.0);
    let mut total = 0;
    for p in &l.pages {
        assert!(!p.lines.is_empty());
        for line in &p.lines {
            assert!(line.top + line.height <= 5.0 * LINE + 0.5);
        }
        total += p.lines.len();
    }
    assert_eq!(total, (1..12).sum::<usize>());
}

#[test]
fn when_every_rule_points_back_to_the_top_the_page_keeps_what_fits() {
    // 2-line pages: heading + first line fit; the orphan rule pulls the
    // paragraph back to its start, the heading rule pulls the heading with it,
    // which would empty the page. The page keeps what fit instead.
    let pages = shape(&lay(&format!("<h1>T</h1>{}", para(5)), 2.0));
    assert_eq!(pages[0], vec![(0, 0), (1, 0)], "{pages:?}");
    let total: usize = pages.iter().map(Vec::len).sum();
    assert_eq!(total, 6);
}

#[test]
fn a_sentence_on_two_pages_has_rectangles_on_both() {
    // 5 lines on 4-line pages: lines 0-2 on page 1, 3-4 on page 2 (widow rule).
    let l = lay(&para(5), 4.0);
    let anchor = l.blocks[0].anchor.clone().expect("the paragraph is v1's b0000");
    let rects = l.anchor_rects(&anchor, &(0..10));
    let pages: Vec<usize> = rects.iter().map(|r| r.page).collect();
    assert_eq!(pages, vec![0, 0, 0, 1, 1], "one rectangle per line, on its page");
    // Each rectangle sits where its line was placed.
    for (r, line) in rects.iter().zip(l.pages.iter().flat_map(|p| &p.lines)) {
        assert!((r.y - line.top).abs() < LINE, "rect {r:?} vs line top {}", line.top);
    }
    // The last word alone is on page 2. Ranges are in the anchor's text,
    // which has no characters for the <br>s: "l0l1l2l3l4".
    let anchor_text: String = (0..5).map(|i| format!("l{i}")).collect();
    let last = anchor_text.find("l4").unwrap();
    assert_eq!(l.page_of_range(&anchor, &(last..anchor_text.len())), Some(1));
    assert_eq!(l.page_of_range(&anchor, &(0..2)), Some(0));
}

#[test]
fn ranges_after_a_line_break_map_through_the_offsets() {
    // "l0<br/>l1": the box text has a U+2028 the anchor text does not.
    let l = lay(&para(2), 4.0);
    let block = &l.blocks[0];
    let anchor_text = "l0l1"; // v1's renderedText of <p>l0<br/>l1</p>
    let start = anchor_text.find("l1").unwrap();
    let r = block.from_anchor(&(start..anchor_text.len())).unwrap();
    assert_eq!(&block.text[r], "l1");
}
