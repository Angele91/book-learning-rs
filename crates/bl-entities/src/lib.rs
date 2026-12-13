//! Entities in a book.
//!
//! A local GLiNER model ([`detect`]) finds raw mentions in each chapter; they
//! are stored as they are, and [`group`] turns them into entities: aliases
//! joined, and each entity either shown or hidden with the rule that hid it.

pub mod detect;
pub mod group;
pub mod model;

/// A type of entity the model is asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Label {
    /// The key stored with each mention.
    pub key: &'static str,
    /// What the model is asked for. English and specific: in the spike,
    /// Spanish labels and vague ones («técnica») brought common nouns.
    pub prompt: &'static str,
    /// The mean probability an entity needs to be shown.
    pub threshold: f32,
    /// Only names that start with a capital letter: the model also tags
    /// common nouns («niño» as a person, «hotel» as a place).
    pub proper_noun: bool,
}

/// The default labels. Techniques come from Haiku, not from here.
pub const LABELS: &[Label] = &[
    Label { key: "person", prompt: "person", threshold: 0.7, proper_noun: true },
    Label { key: "place", prompt: "place", threshold: 0.7, proper_noun: true },
    Label { key: "work", prompt: "organization or work", threshold: 0.7, proper_noun: true },
    // Concepts come out at 0.52-0.69 in the spike (carisma, autocontrol).
    Label { key: "concept", prompt: "abstract concept", threshold: 0.55, proper_noun: false },
];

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
        other[3].prompt = "concept";
        assert_ne!(labels_signature(LABELS), labels_signature(&other));
    }
}
