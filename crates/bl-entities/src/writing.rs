//! What Haiku writes for a book, after the local model has found its
//! entities: the techniques of each chapter, then a description of each
//! entity shown. Both are stored as they are written, so a book opened
//! meanwhile shows what is done.

use std::collections::HashMap;

use bl_ai::{
    Claude,
    entities::{MODEL, ToDescribe, write_descriptions, write_techniques},
};
use bl_epub::{Epub, anchors::blocks};
use bl_store::{Store, entities::Mention};

use crate::{Error, Label, MIN_MENTIONS, Result, TECHNIQUE, group};

/// A chapter shorter than this teaches nothing worth a call (a title page,
/// an epigraph): done, with no techniques.
const MIN_WORDS: usize = 300;
/// Entities described in one call.
const BATCH: usize = 12;
/// Paragraphs of context per entity, and characters of each.
const CONTEXTS: usize = 3;
const CONTEXT_CHARS: usize = 400;

fn open(epub_path: &str) -> Result<Epub> {
    Epub::open(epub_path).map_err(|e| Error::Epub(e.to_string()))
}

/// A chapter's paragraphs: (anchor, text).
fn paragraphs(epub: &Epub, chapter: usize) -> Vec<(String, String)> {
    epub.chapter(chapter)
        .map(|c| blocks(&c.body).into_iter().map(|b| (b.anchor_id, b.text)).collect())
        .unwrap_or_default()
}

/// Writes the techniques of every chapter not done yet, storing each as it
/// finishes. `on_chapter(done, total)` after each. Returns the techniques
/// found.
pub fn techniques_for_book(
    store: &mut Store,
    claude: &Claude,
    book_id: &str,
    epub_path: &str,
    now: impl Fn() -> i64,
    mut on_chapter: impl FnMut(usize, usize),
) -> Result<usize> {
    let epub = open(epub_path)?;
    let language = epub.meta.language.clone();
    let done = store.technique_chapters_done(book_id)?;
    let total = epub.spine.len();
    let mut found = 0;
    for index in 0..total {
        if done.contains(&(index as i64)) {
            continue;
        }
        let paras = paragraphs(&epub, index);
        let words: usize = paras.iter().map(|(_, t)| t.split_whitespace().count()).sum();
        let techniques = if words < MIN_WORDS { Vec::new() } else { write_techniques(claude, &paras, &language)? };
        found += techniques.len();
        let mentions: Vec<Mention> = techniques
            .iter()
            .flat_map(|t| {
                t.quotes.iter().map(|(anchor, range)| Mention {
                    chapter_index: index as i64,
                    block_id: anchor.clone(),
                    start: range.start as i64,
                    end: range.end as i64,
                    text: t.name.clone(),
                    label: TECHNIQUE.into(),
                    probability: 1.0,
                })
            })
            .collect();
        store.store_chapter_techniques(book_id, index as i64, &mentions, MODEL, now())?;
        on_chapter(index + 1, total);
    }
    Ok(found)
}

/// The entities of a book as the reader sees them: grouped with every kind
/// (the reader's too), corrected.
pub fn entities(store: &Store, book_id: &str) -> Result<(Vec<Mention>, Vec<group::Entity>, Vec<Label>)> {
    let mentions = store.entity_mentions(book_id)?;
    let all = crate::all_kinds(store)?;
    let mut es = group::group(&mentions, &all, MIN_MENTIONS);
    group::apply_overrides(&mut es, &store.entity_overrides(book_id)?);
    Ok((mentions, es, all))
}

/// `text` around byte `at`, at most [`CONTEXT_CHARS`] characters, on
/// character boundaries.
fn around(text: &str, at: usize) -> String {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.len() <= CONTEXT_CHARS {
        return text.trim().to_string();
    }
    let centre = chars.iter().position(|(b, _)| *b >= at).unwrap_or(0);
    let start = centre.saturating_sub(CONTEXT_CHARS / 3).min(chars.len() - CONTEXT_CHARS);
    let s: String = chars[start..start + CONTEXT_CHARS].iter().map(|(_, c)| c).collect();
    format!("…{}…", s.trim())
}

/// Describes the entities `keys` (any of the book's, shown or not), in
/// batches, storing each batch. Returns how many were described.
pub fn describe(store: &Store, claude: &Claude, book_id: &str, epub_path: &str, keys: &[String], now: impl Fn() -> i64) -> Result<usize> {
    if keys.is_empty() {
        return Ok(0);
    }
    let epub = open(epub_path)?;
    let language = epub.meta.language.clone();
    let (mentions, es, all) = entities(store, book_id)?;
    let mut chapters: HashMap<i64, HashMap<String, String>> = HashMap::new();
    let mut items = Vec::new();
    for e in es.iter().filter(|e| keys.contains(&e.key)) {
        let mut context = Vec::new();
        let mut seen = Vec::new();
        for &i in &e.mentions {
            let m = &mentions[i];
            if seen.contains(&(m.chapter_index, &m.block_id)) {
                continue;
            }
            seen.push((m.chapter_index, &m.block_id));
            let chapter = chapters
                .entry(m.chapter_index)
                .or_insert_with(|| paragraphs(&epub, m.chapter_index.max(0) as usize).into_iter().collect());
            if let Some(text) = chapter.get(&m.block_id) {
                context.push(around(text, m.start.max(0) as usize));
            }
            if context.len() == CONTEXTS {
                break;
            }
        }
        let kind = all.iter().find(|k| k.key == e.label).map_or(e.label.as_str(), |k| k.name.as_ref());
        items.push(ToDescribe { key: e.key.clone(), name: e.name.clone(), kind: kind.to_string(), context });
    }
    let mut described = 0;
    for batch in items.chunks(BATCH) {
        for (key, text) in write_descriptions(claude, batch, &language)? {
            store.set_entity_description(book_id, &key, &text, false, now())?;
            described += 1;
        }
    }
    Ok(described)
}

/// Describes every entity shown that has no description yet and is not in
/// `tried` (one Haiku left out is not asked again in this run), adding
/// them to it.
pub fn describe_book(
    store: &Store,
    claude: &Claude,
    book_id: &str,
    epub_path: &str,
    tried: &mut std::collections::HashSet<String>,
    now: impl Fn() -> i64,
) -> Result<usize> {
    let have = store.entity_descriptions(book_id)?;
    let (_, es, _) = entities(store, book_id)?;
    let keys: Vec<String> = es
        .into_iter()
        .filter(|e| e.hidden.is_none() && !have.contains_key(&e.key))
        .map(|e| e.key)
        .filter(|k| tried.insert(format!("{book_id}/{k}")))
        .collect();
    describe(store, claude, book_id, epub_path, &keys, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_is_cut_around_the_mention_on_char_boundaries() {
        let short = "Ninon sedujo a todos.";
        assert_eq!(around(short, 0), short);
        let long = format!("{}Ninon de Lenclos{}", "á".repeat(600), "é".repeat(600));
        let at = long.find("Ninon").unwrap();
        let c = around(&long, at);
        assert!(c.contains("Ninon de Lenclos"), "{c}");
        assert!(c.chars().count() <= CONTEXT_CHARS + 2);
    }
}
