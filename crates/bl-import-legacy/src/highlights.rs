//! v1's highlights, placed on this app's text.
//!
//! v1 kept each highlight as a block id and offsets in UTF-16 units of the
//! block's text (JavaScript string indices). This app keeps bytes. Each one is
//! placed by converting the offsets on this app's text of the same block and
//! checking the words there match the quote v1 stored; where they don't, the
//! quote is looked for in the block, and used if it appears exactly once.
//! What cannot be placed is counted, not guessed.

use std::collections::HashMap;
use std::ops::Range;

/// One v1 highlight, as read.
#[derive(Debug, Clone)]
pub struct V1Highlight {
    pub id: String,
    pub book_id: String,
    pub chapter_index: i64,
    pub block_id: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub color: String,
    pub note: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// The byte index of UTF-16 offset `units` in `text`, if it falls on a
/// character boundary inside it.
pub fn utf16_to_byte(text: &str, units: usize) -> Option<usize> {
    let mut seen = 0;
    for (byte, ch) in text.char_indices() {
        if seen == units {
            return Some(byte);
        }
        seen += ch.len_utf16();
        if seen > units {
            return None;
        }
    }
    (seen == units).then_some(text.len())
}

/// Words compared loosely: whitespace runs as one space, ends trimmed.
fn loose(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where `h` sits in `block` (this app's text of its block), in bytes.
pub fn place(block: &str, h: &V1Highlight) -> Option<Range<usize>> {
    let quote = loose(&h.text);
    if quote.is_empty() {
        return None;
    }
    if let (Some(a), Some(b)) = (utf16_to_byte(block, h.start), utf16_to_byte(block, h.end))
        && a < b
        && loose(&block[a..b]) == quote
    {
        return Some(a..b);
    }
    // The offsets drifted: the quote itself, if it is there exactly once.
    let mut found = block.match_indices(h.text.trim());
    match (found.next(), found.next()) {
        (Some((at, s)), None) => Some(at..at + s.len()),
        _ => None,
    }
}

/// Each book's chapters' block texts, by (chapter, block id), read from its
/// EPUB in this app's folder.
pub fn block_texts(epub_path: &str) -> HashMap<(i64, String), String> {
    let mut out = HashMap::new();
    let Ok(epub) = bl_epub::Epub::open(epub_path) else { return out };
    for i in 0..epub.spine.len() {
        if let Ok(ch) = epub.chapter(i) {
            for b in bl_epub::blocks(&ch.body) {
                out.insert((i as i64, b.anchor_id), b.text);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hl(start: usize, end: usize, text: &str) -> V1Highlight {
        V1Highlight {
            id: "h".into(),
            book_id: "b".into(),
            chapter_index: 0,
            block_id: "b0001".into(),
            start,
            end,
            text: text.into(),
            color: "yellow".into(),
            note: None,
            created_at: 1,
            updated_at: 1,
        }
    }

    #[test]
    fn utf16_offsets_become_bytes_past_accents_and_emoji() {
        let t = "Él dijo «sí» 😀 y fue.";
        // "sí" starts after "Él dijo «": 9 UTF-16 units, 11 bytes (É, « are 2 bytes).
        assert_eq!(utf16_to_byte(t, 9), Some(11));
        // The emoji is 2 UTF-16 units; inside it is no boundary.
        let emoji = t.find('😀').unwrap();
        let units = t[..emoji].encode_utf16().count();
        assert_eq!(utf16_to_byte(t, units), Some(emoji));
        assert_eq!(utf16_to_byte(t, units + 1), None);
        assert_eq!(utf16_to_byte(t, t.encode_utf16().count()), Some(t.len()));
    }

    #[test]
    fn a_highlight_is_placed_by_offsets_then_by_its_quote() {
        let block = "Él dijo «sí» y luego se fue sin decir nada más.";
        let units = |s: &str| block[..block.find(s).unwrap()].encode_utf16().count();
        let start = units("luego");
        let r = place(block, &hl(start, start + "luego se fue".len(), "luego se fue")).unwrap();
        assert_eq!(&block[r], "luego se fue");
        // Offsets off by a few (this app's text differs a little): the quote still lands.
        let r = place(block, &hl(start + 3, start + 15, "luego se fue")).unwrap();
        assert_eq!(&block[r], "luego se fue");
        // A quote that is not there, or is there twice, is not guessed.
        assert_eq!(place(block, &hl(0, 5, "nunca")), None);
        assert_eq!(place("la la", &hl(9, 11, "la")), None);
    }
}
