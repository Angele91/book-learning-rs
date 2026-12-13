//! What a generated index is built from (v1's `epub/outline-probe.ts` and
//! `epub/toc-quality.ts`): whether a book's own contents are usable, and, when
//! they are not, the candidate points a section could start at.
//!
//! A candidate is a *point inside a file* (a spine index and a block anchor),
//! because many EPUBs are one enormous XHTML file. Candidates are every
//! heading — a real `h1`-`h6`, or a short line set entirely in bold or italic —
//! and, in a long file with no headings at all, a cut every 2,500 words that
//! the model is free to reject.

use crate::{
    anchors::blocks_with_elements,
    container::{TocEntry, TocSource},
    xml::{Element, Node},
};

pub const OPENING_WORDS: usize = 40;
pub const HEADING_CHARS: usize = 120;
pub const BREAKPOINT_WORDS: usize = 2_500;
pub const MAX_CANDIDATES_PER_FILE: usize = 400;
const TITLE_CHARS: usize = 90;

/// One candidate point, as the model is shown it.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub spine_index: usize,
    pub anchor_id: String,
    /// 1-6 for `h1`-`h6`, 0 for an emphasised line or a cut.
    pub level: u8,
    pub heading: String,
    pub opening: String,
    /// Words from here to the next candidate.
    pub words: usize,
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn count_words(s: &str) -> usize {
    s.split_whitespace().count()
}

/// A short line made only of bold or italic: a title the book set apart.
fn looks_titled(el: &Element) -> bool {
    let text = one_line(&el.text_content());
    if text.is_empty() || text.chars().count() > TITLE_CHARS {
        return false;
    }
    let kids: Vec<&Element> = el.elements().collect();
    if kids.is_empty()
        || !kids
            .iter()
            .all(|c| matches!(c.local_name().to_lowercase().as_str(), "b" | "strong" | "em" | "i"))
    {
        return false;
    }
    let bare: String = el
        .children
        .iter()
        .filter_map(|n| match n {
            Node::Text(t) => Some(t.trim()),
            _ => None,
        })
        .collect();
    if !bare.is_empty() {
        return false;
    }
    let first = text.chars().next().unwrap_or(' ');
    if first.is_lowercase() {
        return false;
    }
    !text.ends_with(['.', ',', ';', ':'])
}

/// Spreads `at` evenly down to the cap (keeps the first).
fn within_cap(at: Vec<usize>) -> Vec<usize> {
    if at.len() <= MAX_CANDIDATES_PER_FILE {
        return at;
    }
    let step = at.len() as f64 / MAX_CANDIDATES_PER_FILE as f64;
    let mut kept: Vec<usize> = (0..MAX_CANDIDATES_PER_FILE)
        .map(|i| at[(i as f64 * step) as usize])
        .collect();
    kept.dedup();
    kept
}

/// The candidates of one chapter body.
pub fn probe_body(body: &Element, spine_index: usize) -> Vec<Probe> {
    let blocks = blocks_with_elements(body);
    if blocks.is_empty() {
        return Vec::new();
    }
    let level: Vec<u8> = blocks
        .iter()
        .map(|(el, _)| match el.local_name().to_lowercase().as_str() {
            "h1" => 1,
            "h2" => 2,
            "h3" => 3,
            "h4" => 4,
            "h5" => 5,
            "h6" => 6,
            _ => 0,
        })
        .collect();
    let heading: Vec<bool> = blocks
        .iter()
        .zip(&level)
        .map(|((el, _), l)| *l > 0 || looks_titled(el))
        .collect();
    let words: Vec<usize> = blocks.iter().map(|(_, b)| count_words(&b.text)).collect();

    let mut at = vec![0];
    at.extend((1..blocks.len()).filter(|&i| heading[i]));
    if at.len() < 2 && words.iter().sum::<usize>() > BREAKPOINT_WORDS {
        let mut run = 0;
        for i in 0..blocks.len() - 1 {
            run += words[i];
            if run > BREAKPOINT_WORDS {
                at.push(i + 1);
                run = 0;
            }
        }
    }
    let kept = within_cap(at);
    kept.iter()
        .enumerate()
        .map(|(n, &start)| {
            let end = kept.get(n + 1).copied().unwrap_or(blocks.len());
            let title = if heading[start] {
                let t = one_line(&blocks[start].1.text);
                t.chars().take(HEADING_CHARS).collect::<String>().trim_end().to_string()
            } else {
                String::new()
            };
            let mut opening: Vec<String> = Vec::new();
            for i in start..blocks.len() {
                if opening.len() >= OPENING_WORDS {
                    break;
                }
                if heading[i] {
                    continue;
                }
                for w in blocks[i].1.text.split_whitespace() {
                    opening.push(w.to_string());
                    if opening.len() == OPENING_WORDS {
                        break;
                    }
                }
            }
            Probe {
                spine_index,
                anchor_id: blocks[start].1.anchor_id.clone(),
                level: level[start],
                heading: title,
                opening: opening.join(" "),
                words: words[start..end].iter().sum(),
            }
        })
        .collect()
}

/// Every candidate in the book, in reading order.
pub fn probe_book(epub: &crate::Epub) -> Vec<Probe> {
    (0..epub.spine.len())
        .filter_map(|i| epub.chapter(i).ok().map(|ch| probe_body(&ch.body, i)))
        .flatten()
        .collect()
}

/// The paragraph a `#fragment` link lands on: the first leaf block that is,
/// contains, or comes after the element with that id.
pub fn anchor_for_fragment(body: &Element, fragment: &str) -> Option<String> {
    fn has_id(e: &Element, id: &str) -> bool {
        e.attr("id") == Some(id) || e.elements().any(|c| has_id(c, id))
    }
    let blocks = blocks_with_elements(body);
    if let Some((_, b)) = blocks.iter().find(|(el, _)| has_id(el, fragment)) {
        return Some(b.anchor_id.clone());
    }
    // The id is on something that is not inside a leaf block (a section, an
    // empty anchor before a heading): take the first block after it in order.
    let mut seen = false;
    let mut found = None;
    fn walk<'a>(e: &'a Element, id: &str, seen: &mut bool, leaves: &[&'a Element], found: &mut Option<&'a Element>) {
        if found.is_some() {
            return;
        }
        if e.attr("id") == Some(id) {
            *seen = true;
        }
        if *seen && leaves.iter().any(|l| std::ptr::eq(*l, e)) {
            *found = Some(e);
            return;
        }
        for c in e.elements() {
            walk(c, id, seen, leaves, found);
        }
    }
    let leaves: Vec<&Element> = blocks.iter().map(|(el, _)| *el).collect();
    walk(body, fragment, &mut seen, &leaves, &mut found);
    let el = found?;
    blocks
        .iter()
        .find(|(e, _)| std::ptr::eq(*e, el))
        .map(|(_, b)| b.anchor_id.clone())
}

/// A chapter's stretches: one per index entry that starts inside it, each
/// running to the next. Text before the first entry belongs to the first
/// stretch. With one entry or none the chapter is one stretch, keyed `''`
/// (v1's rule: `''` is the whole file).
pub fn split_units(blocks: &[crate::anchors::Block], starts: &[String]) -> Vec<(String, std::ops::Range<usize>)> {
    let mut at: Vec<(usize, &String)> = starts
        .iter()
        .filter_map(|a| blocks.iter().position(|b| &b.anchor_id == a).map(|i| (i, a)))
        .collect();
    at.sort();
    at.dedup_by_key(|(i, _)| *i);
    if at.len() <= 1 {
        return vec![(String::new(), 0..blocks.len())];
    }
    let mut out = Vec::new();
    for (n, (i, a)) in at.iter().enumerate() {
        let start = if n == 0 { 0 } else { *i };
        let end = at.get(n + 1).map_or(blocks.len(), |(j, _)| *j);
        out.push(((*a).clone(), start..end));
    }
    out
}

/// Whether a book's own contents can be used (v1's verdicts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TocVerdict {
    Good,
    /// No contents at all.
    Missing,
    /// One or two entries for a whole long book.
    Monolith,
    /// Only file names (the spine listing).
    FileNames,
    /// Every entry says the same thing ("Chapter").
    Uniform,
    /// Most files are not reachable from it.
    Sparse,
}

pub const MIN_COVERAGE: f64 = 0.5;
pub const SPARSE_FLOOR: usize = 6;
pub const MONOLITH_WORDS: usize = 20_000;

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

pub fn toc_quality(toc: &[TocEntry], spine_len: usize, words: Option<usize>) -> TocVerdict {
    if toc.is_empty() {
        return TocVerdict::Missing;
    }
    if toc.len() < 3 && words.is_some_and(|w| w >= MONOLITH_WORDS) {
        return TocVerdict::Monolith;
    }
    if toc.iter().all(|t| t.source == TocSource::Spine) {
        return TocVerdict::FileNames;
    }
    if toc.len() >= 3 && toc.iter().all(|t| squash(&t.label) == squash(&toc[0].label)) {
        return TocVerdict::Uniform;
    }
    let reached: std::collections::HashSet<usize> = toc.iter().map(|t| t.chapter_index).collect();
    let coverage = if spine_len == 0 { 0.0 } else { reached.len() as f64 / spine_len as f64 };
    if coverage < MIN_COVERAGE && spine_len >= SPARSE_FLOOR {
        return TocVerdict::Sparse;
    }
    TocVerdict::Good
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::parse;

    #[test]
    fn headings_and_emphasised_lines_are_candidates() {
        let body = parse(
            "<body><p>intro text here</p><h2>Uno</h2><p>a b c</p>\
             <p><b>Título en negrita</b></p><p>d e</p><p><i>no.</i></p><p>Texto <b>suelto</b></p></body>",
        )
        .unwrap();
        let p = probe_body(&body, 3);
        let got: Vec<(&str, u8, &str)> = p.iter().map(|x| (x.anchor_id.as_str(), x.level, x.heading.as_str())).collect();
        assert_eq!(
            got,
            vec![("b0000", 0, ""), ("b0001", 2, "Uno"), ("b0003", 0, "Título en negrita")],
            "a line ending in '.' or with bare text is not a title"
        );
        // As in v1: up to 40 words from here on, skipping headings, even past
        // the next candidate.
        assert_eq!(p[1].opening, "a b c d e no. Texto suelto");
        assert_eq!(p[0].words, 3);
        assert_eq!(p[1].words, 1 + 3);
    }

    #[test]
    fn a_chapter_splits_at_its_entries() {
        let body = parse("<body><p>a</p><p>b</p><p>c</p><p>d</p></body>").unwrap();
        let bs = crate::blocks(&body);
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(split_units(&bs, &s(&["b0001", "b0003"])), vec![("b0001".into(), 0..3), ("b0003".into(), 3..4)]);
        assert_eq!(split_units(&bs, &s(&["b0000"])), vec![(String::new(), 0..4)]);
        assert_eq!(split_units(&bs, &s(&["b0003", "b0001", "nope"])), vec![("b0001".into(), 0..3), ("b0003".into(), 3..4)]);
    }

    #[test]
    fn fragments_land_on_their_paragraph() {
        let body = parse(
            r#"<body><p>a</p><a id="sec2"/><h2>Dos</h2><p id="x">b <span id="deep">c</span></p></body>"#,
        )
        .unwrap();
        assert_eq!(anchor_for_fragment(&body, "x").as_deref(), Some("b0002"));
        assert_eq!(anchor_for_fragment(&body, "deep").as_deref(), Some("b0002"));
        assert_eq!(anchor_for_fragment(&body, "sec2").as_deref(), Some("b0001"), "the heading after the empty anchor");
        assert_eq!(anchor_for_fragment(&body, "nope"), None);
    }

    #[test]
    fn a_long_file_without_headings_is_cut_every_2500_words() {
        let para = format!("<p>{}</p>", vec!["w"; 1000].join(" "));
        let body = parse(&format!("<body>{}</body>", para.repeat(8))).unwrap();
        let p = probe_body(&body, 0);
        // 8,000 words: a cut after each run that passes 2,500.
        assert_eq!(p.iter().map(|x| x.anchor_id.as_str()).collect::<Vec<_>>(), vec!["b0000", "b0003", "b0006"]);
        assert_eq!(p.iter().map(|x| x.words).sum::<usize>(), 8_000);
    }

    fn entry(label: &str, chapter: usize, source: TocSource) -> TocEntry {
        TocEntry {
            label: label.into(),
            href: String::new(),
            chapter_index: chapter,
            anchor: None,
            depth: 0,
            source,
        }
    }

    #[test]
    fn toc_verdicts() {
        assert_eq!(toc_quality(&[], 10, None), TocVerdict::Missing);
        let one = [entry("Libro", 0, TocSource::Nav)];
        assert_eq!(toc_quality(&one, 1, Some(50_000)), TocVerdict::Monolith);
        let files: Vec<_> = (0..4).map(|i| entry("x.html", i, TocSource::Spine)).collect();
        assert_eq!(toc_quality(&files, 4, None), TocVerdict::FileNames);
        let same: Vec<_> = (0..4).map(|i| entry("Capítulo", i, TocSource::Ncx)).collect();
        assert_eq!(toc_quality(&same, 4, None), TocVerdict::Uniform);
        let sparse: Vec<_> = (0..2).map(|i| entry(&format!("C{i}"), i, TocSource::Nav)).collect();
        assert_eq!(toc_quality(&sparse, 10, None), TocVerdict::Sparse);
        let good: Vec<_> = (0..6).map(|i| entry(&format!("C{i}"), i, TocSource::Nav)).collect();
        assert_eq!(toc_quality(&good, 8, None), TocVerdict::Good);
    }
}
