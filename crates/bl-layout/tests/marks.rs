//! Entity marks: the marked bytes of an anchor's text are drawn bold in the
//! entity brush, and nothing else is.

use bl_epub::{
    anchors::blocks_with_elements,
    css::{Cascade, ReaderVars},
    xml,
};
use bl_layout::{Brush, Layouter, PageSize};

#[test]
fn a_marked_span_gets_the_entity_brush() {
    let root = xml::parse("<body><p>Hablaba con Ninon de Lenclos en París.</p></body>").unwrap();
    let anchor = blocks_with_elements(&root).into_iter().next().unwrap().1.anchor_id;
    let styled = Cascade::new(&ReaderVars::default()).style(&root);
    let mut layouter = Layouter::new();
    let name = "Ninon de Lenclos";
    let start = "Hablaba con ".len();
    layouter.marks.insert(anchor, vec![(start..start + name.len(), 0)]);
    let l = layouter.layout(&styled, PageSize { width: 600.0, height: 800.0 }, &|_| None);

    let block = &l.blocks[0];
    let mut entity = String::new();
    let mut plain = String::new();
    for line in block.layout.lines() {
        for item in line.items() {
            if let parley::PositionedLayoutItem::GlyphRun(run) = item {
                let r = run.run().text_range();
                let text = &block.text[r];
                match run.style().brush {
                    Brush::Entity(0) => entity.push_str(text),
                    _ => plain.push_str(text),
                }
            }
        }
    }
    assert_eq!(entity.trim(), name);
    assert!(!plain.contains("Ninon"), "{plain}");
}
