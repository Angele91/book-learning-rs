//! Anchors: the stable name of every paragraph, compatible with v1.
//!
//! Every stored row in v1 — concepts, highlights, progress, sessions — points
//! at a block as `b0000`, `b0001`… That number is the block's ordinal among
//! the **leaf blocks** of the chapter body, in document order. v1 also stored,
//! per block, its positional `path`, a hash of its text and the text's length
//! (`anchors` table). This module is a port of `epub/anchors.ts` and
//! `epub/blocks.ts`, rule for rule, and the golden test in
//! `tests/v1_anchors.rs` checks it against all of v1's rows.
//!
//! The rules, as v1 has them:
//!
//! - A **block** is an element whose lower-cased name is in [`BLOCK_TAGS`].
//!   A **leaf block** is a block with no block element anywhere below it.
//! - The walk never enters [`SKIP_TAGS`] or `svg`, stops below a leaf, and
//!   does not recurse into [`VOID_TAGS`].
//! - A path counts **element and text** children only (comments, CDATA and
//!   processing instructions are invisible to it).
//! - The block's text is its text nodes, skipping `SKIP_TAGS` and `svg`.
//! - The hash is 32-bit FNV-1a over the text's **UTF-16 code units**, as
//!   `charCodeAt` sees it; the length is in UTF-16 code units too.

use crate::xml::{Element, Node};

pub const BLOCK_TAGS: &[&str] = &[
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "li",
    "dd",
    "dt",
    "blockquote",
    "pre",
    "figcaption",
    "td",
    "th",
    "caption",
    "aside",
    "div",
];

pub const SKIP_TAGS: &[&str] = &[
    "script", "style", "link", "meta", "base", "title", "head", "noscript",
];

pub const VOID_TAGS: &[&str] = &["img", "br", "hr", "source", "col", "wbr", "area", "input"];

/// One leaf block of a chapter.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// `b0000`, `b0001`…
    pub anchor_id: String,
    /// Child indices from the body, joined with `.` (`3.1.0`).
    pub path: String,
    /// The text the renderer puts on the page for this block.
    pub text: String,
}

impl Block {
    /// v1's `textHash`.
    pub fn text_hash(&self) -> String {
        text_hash(&self.text)
    }

    /// Length in UTF-16 code units, as JavaScript's `length`.
    pub fn text_len(&self) -> usize {
        self.text.encode_utf16().count()
    }
}

pub fn anchor_for(ordinal: usize) -> String {
    format!("b{ordinal:04}")
}

/// FNV-1a, 32 bits, over UTF-16 code units; 8 lowercase hex digits.
pub fn text_hash(s: &str) -> String {
    let mut h: u32 = 0x811c_9dc5;
    for unit in s.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(0x0100_0193);
    }
    format!("{h:08x}")
}

fn lower(name: &str) -> String {
    name.to_lowercase()
}

/// v1's `isLeafBlock`: the element's own name is compared lower-cased (as
/// `tagName.toLowerCase()`), its descendants by local name, case-sensitive
/// (as `querySelector` does in an XML document).
pub fn is_leaf_block(el: &Element) -> bool {
    BLOCK_TAGS.contains(&lower(&el.name).as_str())
        && !el.any_descendant(&|d| BLOCK_TAGS.contains(&d.local_name()))
}

/// v1's `renderedText`.
pub fn rendered_text(el: &Element) -> String {
    let mut out = String::new();
    fn walk(el: &Element, out: &mut String) {
        for child in &el.children {
            match child {
                Node::Text(t) => out.push_str(t),
                Node::Element(e) => {
                    let tag = lower(&e.name);
                    if SKIP_TAGS.contains(&tag.as_str()) || tag == "svg" {
                        continue;
                    }
                    walk(e, out);
                }
                Node::Other => {}
            }
        }
    }
    let tag = lower(&el.name);
    if !(SKIP_TAGS.contains(&tag.as_str()) || tag == "svg") {
        walk(el, &mut out);
    }
    out
}

/// v1's `buildAnchors`: every leaf block of `body`, numbered in order.
pub fn blocks(body: &Element) -> Vec<Block> {
    blocks_with_elements(body).into_iter().map(|(_, b)| b).collect()
}

/// [`blocks`], each with the element it names — what layout needs to put an
/// anchor on the box it draws.
pub fn blocks_with_elements(body: &Element) -> Vec<(&Element, Block)> {
    let mut out = Vec::new();
    fn descend<'a>(el: &'a Element, path: &mut Vec<usize>, out: &mut Vec<(&'a Element, Block)>) {
        let tag = lower(&el.name);
        if SKIP_TAGS.contains(&tag.as_str()) || tag == "svg" {
            return;
        }
        if is_leaf_block(el) {
            let block = Block {
                anchor_id: anchor_for(out.len()),
                path: join(path),
                text: rendered_text(el),
            };
            out.push((el, block));
            return;
        }
        if VOID_TAGS.contains(&tag.as_str()) {
            return;
        }
        walk_children(el, path, out);
    }
    fn walk_children<'a>(el: &'a Element, path: &mut Vec<usize>, out: &mut Vec<(&'a Element, Block)>) {
        let mut i = 0;
        for child in &el.children {
            match child {
                Node::Element(e) => {
                    path.push(i);
                    descend(e, path, out);
                    path.pop();
                    i += 1;
                }
                // Text nodes hold no blocks, but they take a slot in the path.
                Node::Text(_) => i += 1,
                Node::Other => {}
            }
        }
    }
    fn join(path: &[usize]) -> String {
        path.iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(".")
    }
    walk_children(body, &mut Vec::new(), &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    fn body(src: &str) -> Element {
        parse(src).unwrap()
    }

    #[test]
    fn hash_matches_v1_known_values() {
        // FNV-1a of the empty string is the offset basis.
        assert_eq!(text_hash(""), "811c9dc5");
        // "a": (0x811c9dc5 ^ 0x61) * 0x01000193 mod 2^32.
        assert_eq!(text_hash("a"), "e40c292c");
    }

    #[test]
    fn hash_uses_utf16_units() {
        // An astral character is two UTF-16 units: the hash must see both.
        let astral = text_hash("𝄞");
        let units: Vec<u16> = "𝄞".encode_utf16().collect();
        assert_eq!(units.len(), 2);
        let mut h: u32 = 0x811c_9dc5;
        for u in units {
            h ^= u32::from(u);
            h = h.wrapping_mul(0x0100_0193);
        }
        assert_eq!(astral, format!("{h:08x}"));
    }

    #[test]
    fn numbers_leaf_blocks_and_counts_text_in_paths() {
        let b = blocks(&body(
            "<body>\n<div>\n  <p>uno</p>\n  <p>dos <em>tres</em></p>\n</div>\n<h1>t</h1></body>",
        ));
        let got: Vec<_> = b
            .iter()
            .map(|b| (b.anchor_id.as_str(), b.path.as_str(), b.text.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("b0000", "1.1", "uno"),
                ("b0001", "1.3", "dos tres"),
                ("b0002", "3", "t"),
            ]
        );
    }

    #[test]
    fn a_div_with_only_inline_content_is_a_leaf() {
        let b = blocks(&body("<body><div>solo <span>texto</span></div></body>"));
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].path, "0");
    }

    #[test]
    fn comments_do_not_take_a_path_slot() {
        let b = blocks(&body("<body><!-- c --><p>a</p></body>"));
        assert_eq!(b[0].path, "0");
    }

    #[test]
    fn svg_and_skip_tags_are_never_walked_or_read() {
        let b = blocks(&body(
            "<body><svg><p>no</p></svg><p>sí<noscript>no</noscript></p></body>",
        ));
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].path, "1");
        assert_eq!(b[0].text, "sí");
    }

    #[test]
    fn void_elements_are_not_entered() {
        // Malformed, but the walk must stop at img exactly as v1 does.
        let b = blocks(&body("<body><img><p>x</p></img><p>y</p></body>"));
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].text, "y");
    }

    #[test]
    fn length_is_in_utf16_units() {
        let b = blocks(&body("<body><p>é𝄞</p></body>"));
        assert_eq!(b[0].text_len(), 3);
    }
}
