//! The rectangles of a highlighted range cover the text they light: in a
//! justified paragraph, a line in the middle of the range reaches as far as
//! its words do.

use bl_epub::{
    anchors::blocks_with_elements,
    css::{Cascade, ReaderVars},
    xml,
};
use bl_layout::{Layouter, PageSize};

#[test]
fn a_justified_middle_line_is_lit_to_its_last_word() {
    let text = "uno dos tres cuatro cinco seis siete ocho nueve diez ".repeat(12);
    let root = xml::parse(&format!(r#"<body><p style="text-align: justify">{text}</p></body>"#)).unwrap();
    let anchor = blocks_with_elements(&root).into_iter().next().unwrap().1.anchor_id;
    let styled = Cascade::new(&ReaderVars::default()).style(&root);
    let l = Layouter::new().layout(&styled, PageSize { width: 400.0, height: 2000.0 }, &|_| None);

    let rects = l.anchor_rects(&anchor, &(0..text.trim_end().len()));
    assert!(rects.len() >= 4, "several lines: {rects:?}");
    // The first line starts at the margin and is full (justified), so its
    // right edge is where every full line's words end.
    let right = |r: &bl_layout::PageRect| r.x + r.width;
    let full = right(&rects[0]);
    for r in &rects[1..rects.len() - 1] {
        assert!((right(r) - full).abs() < 0.5, "a middle line ends at {} and the first at {full}", right(r));
    }
}
