//! Print the table of contents bl-epub reads from a file.
fn main() {
    let path = std::env::args().nth(1).expect("epub path");
    let epub = bl_epub::Epub::open(&path).expect("open");
    println!("spine {} toc {}", epub.spine.len(), epub.toc.len());
    let only: Option<String> = std::env::args().nth(2);
    for t in &epub.toc {
        if only.as_deref().is_some_and(|o| !t.label.contains(o)) {
            continue;
        }
        let block = t.anchor.as_deref().and_then(|f| {
            let ch = epub.chapter(t.chapter_index).ok()?;
            bl_epub::outline::anchor_for_fragment(&ch.body, f)
        });
        println!("{} {} ch{} {:?} -> {:?}", "  ".repeat(t.depth), t.label, t.chapter_index, t.anchor, block);
    }
}
