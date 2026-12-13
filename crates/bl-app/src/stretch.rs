//! Which stretch of a chapter the voice has read to its end.
//!
//! A stretch is the text between two index entries (`split_units`). It is
//! read when the voice has sounded at least 98 % of its sentences (v1's
//! `END_RATIO`): only the voice counts as reading, and skipping a sentence or
//! two by paging does not undo a stretch that was listened to.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use bl_epub::{Epub, anchors::Block, outline::split_units};
use bl_store::Store;

pub const END_RATIO: f64 = 0.98;

#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    pub key: String,
    pub title: String,
    pub blocks: Range<usize>,
}

pub struct Tracker {
    pub chapter: usize,
    pub stretches: Vec<Stretch>,
    unit_of_anchor: HashMap<String, usize>,
    /// Sentences per stretch, as the voice plan cut them.
    total: Vec<usize>,
    /// Sentences heard, per stretch: (anchor, start byte).
    heard: Vec<HashSet<(String, usize)>>,
    done: HashSet<usize>,
}

impl Tracker {
    /// `sentences` is the voice plan of the whole chapter: (anchor, start).
    pub fn new(chapter: usize, blocks: &[Block], stretches: Vec<Stretch>, sentences: &[(String, usize)]) -> Self {
        let mut unit_of_anchor = HashMap::new();
        for (u, s) in stretches.iter().enumerate() {
            for b in &blocks[s.blocks.clone()] {
                unit_of_anchor.insert(b.anchor_id.clone(), u);
            }
        }
        let mut total = vec![0; stretches.len()];
        for (a, _) in sentences {
            if let Some(&u) = unit_of_anchor.get(a) {
                total[u] += 1;
            }
        }
        Tracker {
            chapter,
            heard: vec![HashSet::new(); stretches.len()],
            stretches,
            unit_of_anchor,
            total,
            done: HashSet::new(),
        }
    }

    /// The stretch `anchor` is in, and how much of it the voice has sounded
    /// (0..1).
    pub fn progress(&self, anchor: &str) -> Option<(usize, f32)> {
        let &u = self.unit_of_anchor.get(anchor)?;
        Some((u, (self.heard[u].len() as f32 / self.total[u].max(1) as f32).min(1.0)))
    }

    /// The stretch a paragraph belongs to.
    pub fn unit_of(&self, anchor: &str) -> Option<usize> {
        self.unit_of_anchor.get(anchor).copied()
    }

    /// The voice sounded this sentence. Returns the stretch it completed, once.
    pub fn heard(&mut self, anchor: &str, start: usize) -> Option<&Stretch> {
        let &u = self.unit_of_anchor.get(anchor)?;
        self.heard[u].insert((anchor.to_string(), start));
        let ratio = self.heard[u].len() as f64 / self.total[u].max(1) as f64;
        if ratio >= END_RATIO && self.done.insert(u) {
            return self.stretches.get(u);
        }
        None
    }
}

/// A chapter's stretches: from the generated index when the book has one,
/// else from its own contents; titled by their entry.
pub fn stretches(store: &Store, book_id: &str, epub: &Epub, chapter: usize, blocks: &[Block]) -> Vec<Stretch> {
    let generated: Vec<(String, String)> = store
        .outline(book_id)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| e.chapter_index == chapter as i64)
        .map(|e| (e.anchor_id, e.label))
        .collect();
    stretches_from(epub, chapter, blocks, generated)
}

/// [`stretches`] without the store: `generated` is this chapter's part of
/// the generated index, (anchor, label), empty when the book has none. For
/// threads that cannot hold the store.
pub fn stretches_from(epub: &Epub, chapter: usize, blocks: &[Block], generated: Vec<(String, String)>) -> Vec<Stretch> {
    let entries: Vec<(String, String)> = if !generated.is_empty() {
        generated
    } else {
        let body = epub.chapter(chapter).ok();
        epub.toc
            .iter()
            .filter(|t| t.chapter_index == chapter)
            .filter_map(|t| {
                let anchor = match (&t.anchor, &body) {
                    (Some(f), Some(ch)) => bl_epub::outline::anchor_for_fragment(&ch.body, f)?,
                    _ => blocks.first()?.anchor_id.clone(),
                };
                Some((anchor, t.label.clone()))
            })
            .collect()
    };
    let starts: Vec<String> = entries.iter().map(|(a, _)| a.clone()).collect();
    let chapter_title = entries
        .first()
        .map(|(_, l)| l.clone())
        .unwrap_or_else(|| epub.meta.title.clone());
    split_units(blocks, &starts)
        .into_iter()
        .map(|(key, range)| {
            let title = entries
                .iter()
                .find(|(a, _)| *a == key)
                .map(|(_, l)| l.clone())
                .unwrap_or_else(|| chapter_title.clone());
            Stretch { key, title, blocks: range }
        })
        .collect()
}

/// A chapter's section as the contents shows it: one stretch, with the
/// anchors of its paragraphs and its length (for leaving it out of the book).
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub key: String,
    pub title: String,
    pub anchors: Vec<String>,
    pub chars: i64,
}

/// A chapter's sections, off the window's thread or on it.
pub fn sections_of(epub: &Epub, chapter: usize, generated: Vec<(String, String)>) -> Vec<Section> {
    let Ok(ch) = epub.chapter(chapter) else { return Vec::new() };
    let blocks = bl_epub::blocks(&ch.body);
    stretches_from(epub, chapter, &blocks, generated)
        .into_iter()
        .map(|s| {
            let part = &blocks[s.blocks.clone()];
            Section {
                key: s.key,
                title: s.title,
                anchors: part.iter().map(|b| b.anchor_id.clone()).collect(),
                chars: part.iter().map(|b| b.text.chars().count() as i64).sum(),
            }
        })
        .collect()
}

/// The section holding `anchor` (a contents entry's place); the first when
/// the entry is the file's start or its place is not found.
pub fn section_of_anchor(sections: &[Section], anchor: Option<&str>) -> usize {
    anchor
        .and_then(|a| sections.iter().position(|s| s.anchors.iter().any(|x| x == a)))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(n: usize) -> Block {
        Block { anchor_id: format!("b{n:04}"), path: String::new(), text: "x".into() }
    }

    #[test]
    fn a_stretch_completes_once_when_its_sentences_were_heard() {
        let blocks: Vec<Block> = (0..4).map(block).collect();
        let stretches = vec![
            Stretch { key: "b0000".into(), title: "A".into(), blocks: 0..2 },
            Stretch { key: "b0002".into(), title: "B".into(), blocks: 2..4 },
        ];
        let sentences: Vec<(String, usize)> =
            vec![("b0000".into(), 0), ("b0000".into(), 10), ("b0001".into(), 0), ("b0002".into(), 0), ("b0003".into(), 0)];
        let mut t = Tracker::new(3, &blocks, stretches, &sentences);
        assert!(t.heard("b0000", 0).is_none());
        assert!(t.heard("b0000", 0).is_none(), "the same sentence twice is one");
        assert!(t.heard("b0001", 0).is_none());
        assert_eq!(t.heard("b0000", 10).map(|s| s.title.clone()).as_deref(), Some("A"));
        assert!(t.heard("b0000", 10).is_none(), "reported once");
        assert!(t.heard("b0003", 0).is_none(), "half of B");
        assert!(t.heard("nope", 0).is_none());
    }
}
