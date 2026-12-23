//! Entities in a book.
//!
//! A local GLiNER model ([`detect`]) finds raw mentions in each chapter; they
//! are stored as they are, and [`group`] turns them into entities: aliases
//! joined, and each entity either shown or hidden with the rule that hid it.

pub mod detect;
pub mod group;
pub mod model;
pub mod writing;

use std::borrow::Cow;

/// A type of entity the model is asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// The key stored with each mention.
    pub key: Cow<'static, str>,
    /// What the reader sees (the legend, the panel).
    pub name: Cow<'static, str>,
    /// What the model is asked for. English and specific: in the spike,
    /// Spanish labels and vague ones («técnica») brought common nouns.
    pub prompt: Cow<'static, str>,
    /// The mean probability an entity needs to be shown.
    pub threshold: f32,
    /// Only names that start with a capital letter: the model also tags
    /// common nouns («niño» as a person, «hotel» as a place).
    pub proper_noun: bool,
    /// Mentions an entity needs to be shown; `None`: the book's default
    /// ([`MIN_MENTIONS`]).
    pub min_mentions: Option<usize>,
}

/// Every kind of entity, in the order the legend and the panel list them:
/// the local model's ([`LABELS`]) and then the techniques Haiku writes.
pub const KINDS: &[Label] = &[
    Label { key: Cow::Borrowed("person"), name: Cow::Borrowed("Persona"), prompt: Cow::Borrowed("person"), threshold: 0.7, proper_noun: true, min_mentions: None },
    Label { key: Cow::Borrowed("place"), name: Cow::Borrowed("Lugar"), prompt: Cow::Borrowed("place"), threshold: 0.7, proper_noun: true, min_mentions: None },
    Label {
        key: Cow::Borrowed("work"),
        name: Cow::Borrowed("Obra u organización"),
        prompt: Cow::Borrowed("organization or work"),
        threshold: 0.7,
        proper_noun: true,
        min_mentions: None,
    },
    // Concepts come out at 0.52-0.69 in the spike (carisma, autocontrol).
    Label { key: Cow::Borrowed("concept"), name: Cow::Borrowed("Concepto"), prompt: Cow::Borrowed("abstract concept"), threshold: 0.55, proper_noun: false, min_mentions: None },
    // From Haiku, not the model: no confidence (a quote is in the text or it
    // is dropped), and one quote is enough.
    Label { key: Cow::Borrowed(TECHNIQUE), name: Cow::Borrowed("Técnica"), prompt: Cow::Borrowed(""), threshold: 0.0, proper_noun: false, min_mentions: Some(1) },
];

/// The built-in labels the local model is asked for.
pub const LABELS: &[Label] = KINDS.split_at(4).0;

/// Mean probability a kind the reader added needs to be shown.
pub const CUSTOM_THRESHOLD: f32 = 0.6;

/// A kind the reader added (stored in the library), as a label.
pub fn custom_label(key: &str, name: &str, prompt: &str) -> Label {
    Label {
        key: Cow::Owned(key.to_string()),
        name: Cow::Owned(name.to_string()),
        prompt: Cow::Owned(prompt.to_string()),
        threshold: CUSTOM_THRESHOLD,
        proper_noun: false,
        min_mentions: None,
    }
}

/// What the local model is asked for: the built-in labels, then the
/// reader's.
pub fn model_labels(custom: &[Label]) -> Vec<Label> {
    LABELS.iter().cloned().chain(custom.iter().cloned()).collect()
}

/// The kinds the reader added, as labels.
pub fn custom_labels(store: &bl_store::Store) -> Result<Vec<Label>> {
    Ok(store.entity_labels()?.iter().map(|l| custom_label(&l.key, &l.name, &l.prompt)).collect())
}

/// The reader's rules laid on a kind: a threshold (never under what the
/// model gives at all, nor over 1) and a minimum of mentions.
pub fn with_settings(mut l: Label, s: &bl_store::entities::KindSettings) -> Label {
    if let Some(t) = s.threshold {
        l.threshold = t.clamp(detect::FLOOR, 0.95);
    }
    if let Some(m) = s.min_mentions {
        l.min_mentions = Some(m.max(1));
    }
    l
}

/// Every kind as the reader has it: the built-in ones, then the reader's,
/// with the rules changed in the panel.
pub fn all_kinds(store: &bl_store::Store) -> Result<Vec<Label>> {
    let settings = store.entity_kind_settings()?;
    Ok(kinds(&custom_labels(store)?)
        .into_iter()
        .map(|l| match settings.get(l.key.as_ref()) {
            Some(s) => with_settings(l, s),
            None => l,
        })
        .collect())
}

/// Every kind, in the order the legend, the panel and the colours use: the
/// built-in ones (techniques included), then the reader's.
pub fn kinds(custom: &[Label]) -> Vec<Label> {
    KINDS.iter().cloned().chain(custom.iter().cloned()).collect()
}

/// The key of the kind Haiku writes.
pub const TECHNIQUE: &str = "technique";

/// An entity needs this many mentions in the book to be shown.
pub const MIN_MENTIONS: usize = 3;

/// The labels as one string, stored with each finished chapter: a chapter
/// done with other labels is done again.
pub fn labels_signature(labels: &[Label]) -> String {
    labels.iter().map(|l| format!("{}={}", l.key, l.prompt)).collect::<Vec<_>>().join("|")
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("model: {0}")]
    Model(String),
    #[error("download: {0}")]
    Download(String),
    #[error("book: {0}")]
    Epub(String),
    #[error(transparent)]
    Store(#[from] bl_store::StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("Claude: {0}")]
    Ai(#[from] bl_ai::AiError),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Runs the model on every chapter of a book not yet done with this model
/// and these labels, storing each chapter as it finishes (a book opened
/// meanwhile shows the chapters already done). `on_chapter(done, total)`
/// after each. Returns the mentions stored.
pub fn process_book(
    store: &mut bl_store::Store,
    detector: &detect::Detector,
    book_id: &str,
    epub_path: &str,
    labels: &[Label],
    now: impl Fn() -> i64,
    mut on_chapter: impl FnMut(usize, usize),
) -> Result<usize> {
    let epub = bl_epub::Epub::open(epub_path).map_err(|e| Error::Epub(e.to_string()))?;
    let signature = labels_signature(labels);
    let done = store.entity_chapters_done(book_id, model::MODEL_ID, &signature)?;
    let total = epub.spine.len();
    let mut stored = 0;
    for index in 0..total {
        if done.contains(&(index as i64)) {
            continue;
        }
        // A chapter that does not parse has no text to mark: done, empty.
        let blocks = epub.chapter(index).map(|c| bl_epub::anchors::blocks(&c.body)).unwrap_or_default();
        let mentions = detector.chapter(index as i64, &blocks, labels)?;
        stored += mentions.len();
        store.store_chapter_mentions(book_id, index as i64, &mentions, model::MODEL_ID, &signature, now())?;
        on_chapter(index + 1, total);
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_signature_changes_with_any_prompt() {
        let mut other = LABELS.to_vec();
        other[3].prompt = "concept".into();
        assert_ne!(labels_signature(LABELS), labels_signature(&other));
    }

    #[test]
    fn the_readers_rules_stay_within_what_the_model_gives() {
        use bl_store::entities::KindSettings;
        let person = KINDS[0].clone();
        let low = with_settings(person.clone(), &KindSettings { threshold: Some(0.1), min_mentions: Some(0) });
        assert_eq!((low.threshold, low.min_mentions), (detect::FLOOR, Some(1)));
        let kept = with_settings(person.clone(), &KindSettings::default());
        assert_eq!(kept, person);
    }
}
