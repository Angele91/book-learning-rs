//! The book's entities as the reader draws them (`shift-e`): each shown
//! entity's mentions as bold spans in its kind's colour, and the counts the
//! legend gives, hidden ones included.

use std::collections::HashMap;

use bl_entities::{
    Label,
    group::{Entity, apply_overrides, group},
};
use bl_store::entities::{EntityOverride, Mention};

use crate::book::ChapterMarks;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shown {
    /// By chapter, then anchor: (bytes of the block's text, kind).
    pub marks: HashMap<usize, ChapterMarks>,
    /// Entities drawn, per label (in the labels' order).
    pub counts: Vec<usize>,
    /// Entities found but not drawn (below a threshold, too few mentions,
    /// not a name, removed by the reader).
    pub hidden: usize,
    /// Every entity, shown or not, most mentioned first (the panel).
    pub entities: Vec<Entity>,
    /// The mentions `entities` point into, in reading order.
    pub mentions: Vec<Mention>,
    /// The reader's corrections, by entity key.
    pub overrides: HashMap<String, EntityOverride>,
    /// Every kind, in colour order (`bl_entities::kinds`).
    pub kinds: Vec<Label>,
    /// Descriptions Haiku (or the reader) wrote, by entity key.
    pub descriptions: HashMap<String, String>,
}

pub fn build(
    mentions: Vec<Mention>,
    overrides: HashMap<String, EntityOverride>,
    labels: &[Label],
    min_mentions: usize,
) -> Shown {
    let mut entities = group(&mentions, labels, min_mentions);
    apply_overrides(&mut entities, &overrides);
    let mut shown = Shown { counts: vec![0; labels.len()], ..Default::default() };
    for e in &entities {
        let kind = labels.iter().position(|l| l.key == e.label);
        let (Some(kind), None) = (kind, &e.hidden) else {
            shown.hidden += 1;
            continue;
        };
        shown.counts[kind] += 1;
        for &i in &e.mentions {
            let m = &mentions[i];
            let (Ok(chapter), Ok(start), Ok(end)) =
                (usize::try_from(m.chapter_index), usize::try_from(m.start), usize::try_from(m.end))
            else {
                continue;
            };
            if start < end {
                shown
                    .marks
                    .entry(chapter)
                    .or_default()
                    .entry(m.block_id.clone())
                    .or_default()
                    .push((start..end, kind as u8));
            }
        }
    }
    shown.entities = entities;
    shown.mentions = mentions;
    shown.overrides = overrides;
    // One span per stretch of text: where two overlap, the first wins.
    for chapter in shown.marks.values_mut() {
        for spans in chapter.values_mut() {
            spans.sort_by_key(|(r, _)| (r.start, std::cmp::Reverse(r.end)));
            let mut end = 0;
            spans.retain(|(r, _)| {
                let keep = r.start >= end;
                if keep {
                    end = r.end;
                }
                keep
            });
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(chapter: i64, block: &str, start: i64, text: &str, label: &str, p: f64) -> Mention {
        Mention {
            chapter_index: chapter,
            block_id: block.into(),
            start,
            end: start + text.len() as i64,
            text: text.into(),
            label: label.into(),
            probability: p,
        }
    }

    #[test]
    fn shown_entities_become_spans_and_the_rest_are_counted() {
        let labels = bl_entities::KINDS;
        let mentions = vec![
            m(1, "b0001", 0, "Ninon", "person", 0.9),
            m(1, "b0002", 4, "Ninon", "person", 0.9),
            m(2, "b0000", 10, "Ninon", "person", 0.9),
            // One mention only: hidden, and counted as such.
            m(2, "b0000", 30, "París", "place", 0.9),
        ];
        let s = build(mentions, Default::default(), labels, 3);
        assert_eq!(s.counts, vec![1, 0, 0, 0, 0]);
        assert_eq!(s.hidden, 1);
        assert_eq!(s.marks[&1]["b0001"], vec![(0..5, 0)]);
        assert_eq!(s.marks[&1]["b0002"], vec![(4..9, 0)]);
        assert_eq!(s.marks[&2]["b0000"], vec![(10..15, 0)], "the hidden place is not drawn");
    }

    #[test]
    fn overlapping_spans_keep_the_first() {
        let labels = bl_entities::KINDS;
        let mut mentions = Vec::new();
        for b in ["b0", "b1", "b2"] {
            mentions.push(m(0, b, 0, "Ópera de París", "work", 0.9));
            mentions.push(m(0, b, 9, "París", "place", 0.9));
        }
        let s = build(mentions, Default::default(), labels, 3);
        assert_eq!(s.marks[&0]["b0"], vec![(0.."Ópera de París".len(), 2)]);
    }

    #[test]
    fn a_removed_entity_is_not_drawn_and_a_retyped_one_takes_its_colour() {
        let labels = bl_entities::KINDS;
        let mut mentions = Vec::new();
        for b in ["b0", "b1", "b2"] {
            mentions.push(m(0, b, 0, "Ninon", "person", 0.9));
            mentions.push(m(0, b, 10, "Aura", "concept", 0.3));
        }
        let overrides: HashMap<String, EntityOverride> = [
            ("person:ninon".to_string(), EntityOverride::Removed),
            ("concept:aura".to_string(), EntityOverride::Label("work".into())),
        ]
        .into();
        let s = build(mentions, overrides, labels, 3);
        assert_eq!(s.counts, vec![0, 0, 1, 0, 0]);
        assert_eq!(s.hidden, 1);
        assert_eq!(s.marks[&0]["b0"], vec![(10..14, 2)]);
    }
}
