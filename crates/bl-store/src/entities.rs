//! Raw entity mentions a local model found, stored per chapter, and the
//! reader's corrections to the entities grouped from them.

use std::collections::HashMap;

use rusqlite::params;

use crate::{Result, Store};

/// One span of one block's text, with the label the model gave it.
#[derive(Debug, Clone, PartialEq)]
pub struct Mention {
    pub chapter_index: i64,
    pub block_id: String,
    /// Bytes of the block's text.
    pub start: i64,
    pub end: i64,
    pub text: String,
    pub label: String,
    pub probability: f64,
}

impl Store {
    /// Replaces a chapter's mentions and marks it done, in one transaction:
    /// a chapter is either fully stored or not done.
    pub fn store_chapter_mentions(
        &mut self,
        book_id: &str,
        chapter_index: i64,
        mentions: &[Mention],
        model: &str,
        labels: &str,
        at: i64,
    ) -> Result<()> {
        self.transaction(|c| {
            c.execute(
                "DELETE FROM entity_mentions WHERE book_id = ?1 AND chapter_index = ?2 AND source = 'model'",
                params![book_id, chapter_index],
            )?;
            let mut insert = c.prepare(
                "INSERT INTO entity_mentions (book_id, chapter_index, block_id, start_offset, end_offset, text, label, probability)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for m in mentions {
                insert.execute(params![book_id, chapter_index, m.block_id, m.start, m.end, m.text, m.label, m.probability])?;
            }
            c.execute(
                "INSERT INTO entity_chapters (book_id, chapter_index, model, labels, done_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(book_id, chapter_index) DO UPDATE SET model = ?3, labels = ?4, done_at = ?5",
                params![book_id, chapter_index, model, labels, at],
            )?;
            Ok(())
        })
    }

    /// Chapters done with this model and these labels; chapters done with
    /// another model or other labels count as not done.
    pub fn entity_chapters_done(&self, book_id: &str, model: &str, labels: &str) -> Result<Vec<i64>> {
        let mut stmt = self.conn().prepare(
            "SELECT chapter_index FROM entity_chapters WHERE book_id = ?1 AND model = ?2 AND labels = ?3 ORDER BY chapter_index",
        )?;
        let rows = stmt.query_map(params![book_id, model, labels], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every mention of a book, in reading order.
    pub fn entity_mentions(&self, book_id: &str) -> Result<Vec<Mention>> {
        let mut stmt = self.conn().prepare(
            "SELECT chapter_index, block_id, start_offset, end_offset, text, label, probability FROM entity_mentions
             WHERE book_id = ?1 ORDER BY chapter_index, block_id, start_offset",
        )?;
        let rows = stmt.query_map([book_id], |r| {
            Ok(Mention {
                chapter_index: r.get(0)?,
                block_id: r.get(1)?,
                start: r.get(2)?,
                end: r.get(3)?,
                text: r.get(4)?,
                label: r.get(5)?,
                probability: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

impl Store {
    /// Replaces a chapter's techniques (mentions from Haiku: text = the
    /// technique's name, the span = a quote) and marks it done.
    pub fn store_chapter_techniques(
        &mut self,
        book_id: &str,
        chapter_index: i64,
        mentions: &[Mention],
        model: &str,
        at: i64,
    ) -> Result<()> {
        self.transaction(|c| {
            c.execute(
                "DELETE FROM entity_mentions WHERE book_id = ?1 AND chapter_index = ?2 AND source = 'haiku'",
                params![book_id, chapter_index],
            )?;
            let mut insert = c.prepare(
                "INSERT INTO entity_mentions (book_id, chapter_index, block_id, start_offset, end_offset, text, label, probability, source)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'haiku')",
            )?;
            for m in mentions {
                insert.execute(params![book_id, chapter_index, m.block_id, m.start, m.end, m.text, m.label, m.probability])?;
            }
            c.execute(
                "INSERT INTO entity_technique_chapters (book_id, chapter_index, model, done_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(book_id, chapter_index) DO UPDATE SET model = ?3, done_at = ?4",
                params![book_id, chapter_index, model, at],
            )?;
            Ok(())
        })
    }

    /// Chapters whose techniques are written (with any model).
    pub fn technique_chapters_done(&self, book_id: &str) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn()
            .prepare("SELECT chapter_index FROM entity_technique_chapters WHERE book_id = ?1 ORDER BY chapter_index")?;
        let rows = stmt.query_map([book_id], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores a description. Haiku's never replaces one the reader wrote.
    pub fn set_entity_description(&self, book_id: &str, key: &str, text: &str, by_reader: bool, at: i64) -> Result<()> {
        let source = if by_reader { "reader" } else { "haiku" };
        self.conn().execute(
            "INSERT INTO entity_descriptions (book_id, entity_key, text, source, at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (book_id, entity_key) DO UPDATE SET text = excluded.text, source = excluded.source, at = excluded.at
             WHERE excluded.source = 'reader' OR entity_descriptions.source = 'haiku'",
            params![book_id, key, text, source, at],
        )?;
        Ok(())
    }

    /// A book's descriptions, by entity key.
    pub fn entity_descriptions(&self, book_id: &str) -> Result<std::collections::HashMap<String, String>> {
        let mut stmt = self.conn().prepare("SELECT entity_key, text FROM entity_descriptions WHERE book_id = ?1")?;
        let rows = stmt.query_map([book_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// A kind of entity the reader added.
#[derive(Debug, Clone, PartialEq)]
pub struct CustomLabel {
    pub key: String,
    pub name: String,
    pub prompt: String,
}

impl Store {
    /// The kinds the reader added, oldest first.
    pub fn entity_labels(&self) -> Result<Vec<CustomLabel>> {
        let mut stmt = self.conn().prepare("SELECT key, name, prompt FROM entity_labels ORDER BY created_at, key")?;
        let rows = stmt.query_map([], |r| Ok(CustomLabel { key: r.get(0)?, name: r.get(1)?, prompt: r.get(2)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds a kind: `name` as the reader sees it, `prompt` for the model.
    /// Its key comes from the prompt (`custom-emotion`); the same prompt
    /// twice is the same kind, renamed.
    pub fn add_entity_label(&self, name: &str, prompt: &str, at: i64) -> Result<String> {
        let slug: String = prompt
            .to_lowercase()
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .split('-')
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let key = format!("custom-{slug}");
        self.conn().execute(
            "INSERT INTO entity_labels (key, name, prompt, created_at) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (key) DO UPDATE SET name = excluded.name",
            params![key, name, prompt, at],
        )?;
        Ok(key)
    }

    pub fn delete_entity_label(&self, key: &str) -> Result<()> {
        self.conn().execute("DELETE FROM entity_labels WHERE key = ?1", [key])?;
        self.conn().execute("DELETE FROM entity_kind_settings WHERE kind_key = ?1", [key])?;
        Ok(())
    }

    /// The reader's rules per kind: (threshold, min mentions), each `None`
    /// when left as built in.
    pub fn entity_kind_settings(&self) -> Result<HashMap<String, KindSettings>> {
        let mut stmt = self.conn().prepare("SELECT kind_key, threshold, min_mentions FROM entity_kind_settings")?;
        let rows = stmt.query_map([], |r| {
            let min: Option<i64> = r.get(2)?;
            Ok((
                r.get::<_, String>(0)?,
                KindSettings { threshold: r.get::<_, Option<f64>>(1)?.map(|t| t as f32), min_mentions: min.map(|m| m.max(1) as usize) },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_entity_kind_settings(&self, kind: &str, s: &KindSettings) -> Result<()> {
        self.conn().execute(
            "INSERT INTO entity_kind_settings (kind_key, threshold, min_mentions) VALUES (?1, ?2, ?3)
             ON CONFLICT (kind_key) DO UPDATE SET threshold = excluded.threshold, min_mentions = excluded.min_mentions",
            params![kind, s.threshold.map(f64::from), s.min_mentions.map(|m| m as i64)],
        )?;
        Ok(())
    }

    /// Takes away what the reader wrote about an entity; Haiku's, if any,
    /// is not kept either (a new one is written in the background).
    pub fn delete_entity_description(&self, book_id: &str, key: &str) -> Result<()> {
        self.conn().execute("DELETE FROM entity_descriptions WHERE book_id = ?1 AND entity_key = ?2", [book_id, key])?;
        Ok(())
    }
}

/// A kind's rules as the reader set them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KindSettings {
    pub threshold: Option<f32>,
    pub min_mentions: Option<usize>,
}

/// A reader's correction to one entity of a book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntityOverride {
    /// Another type (a label key: `person`, `place`…).
    Label(String),
    /// Not an entity: a false positive.
    Removed,
}

impl Store {
    /// Corrects entity `key` of a book; `None` takes the correction back.
    pub fn set_entity_override(&self, book_id: &str, key: &str, o: Option<&EntityOverride>, at: i64) -> Result<()> {
        match o {
            None => {
                self.conn()
                    .execute("DELETE FROM entity_overrides WHERE book_id = ?1 AND entity_key = ?2", params![book_id, key])?;
            }
            Some(o) => {
                let label = match o {
                    EntityOverride::Label(l) => Some(l.as_str()),
                    EntityOverride::Removed => None,
                };
                self.conn().execute(
                    "INSERT INTO entity_overrides (book_id, entity_key, label, at) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT (book_id, entity_key) DO UPDATE SET label = excluded.label, at = excluded.at",
                    params![book_id, key, label, at],
                )?;
            }
        }
        Ok(())
    }

    /// A book's corrections, by entity key.
    pub fn entity_overrides(&self, book_id: &str) -> Result<std::collections::HashMap<String, EntityOverride>> {
        let mut stmt = self.conn().prepare("SELECT entity_key, label FROM entity_overrides WHERE book_id = ?1")?;
        let rows = stmt.query_map([book_id], |r| {
            let label: Option<String> = r.get(1)?;
            Ok((r.get(0)?, label.map_or(EntityOverride::Removed, EntityOverride::Label)))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Book, upsert_book};

    fn store_with_book() -> Store {
        let s = Store::open_in_memory().unwrap();
        upsert_book(
            s.conn(),
            &Book {
                id: "b".into(),
                title: "T".into(),
                author: None,
                language: None,
                file_path: "/x".into(),
                cover_path: None,
                added_at: 0,
                last_opened_at: None,
                spine_count: 3,
            },
        )
        .unwrap();
        s
    }

    fn m(chapter: i64, block: &str, start: i64, text: &str) -> Mention {
        Mention {
            chapter_index: chapter,
            block_id: block.into(),
            start,
            end: start + text.len() as i64,
            text: text.into(),
            label: "person".into(),
            probability: 0.9,
        }
    }

    #[test]
    fn a_chapter_is_replaced_whole_and_marked_done() {
        let mut s = store_with_book();
        s.store_chapter_mentions("b", 1, &[m(1, "b0001", 0, "Lenin"), m(1, "b0002", 4, "Evita")], "x", "l", 1).unwrap();
        s.store_chapter_mentions("b", 0, &[m(0, "b0000", 0, "Moisés")], "x", "l", 1).unwrap();
        s.store_chapter_mentions("b", 1, &[m(1, "b0003", 0, "Rasputín")], "x", "l", 2).unwrap();
        let texts: Vec<String> = s.entity_mentions("b").unwrap().into_iter().map(|m| m.text).collect();
        assert_eq!(texts, vec!["Moisés", "Rasputín"]);
        assert_eq!(s.entity_chapters_done("b", "x", "l").unwrap(), vec![0, 1]);
    }

    #[test]
    fn chapters_done_with_another_model_or_labels_are_not_done() {
        let mut s = store_with_book();
        s.store_chapter_mentions("b", 0, &[], "old", "l", 1).unwrap();
        s.store_chapter_mentions("b", 1, &[], "x", "other", 1).unwrap();
        s.store_chapter_mentions("b", 2, &[], "x", "l", 1).unwrap();
        assert_eq!(s.entity_chapters_done("b", "x", "l").unwrap(), vec![2]);
    }

    #[test]
    fn overrides_are_kept_replaced_and_taken_back() {
        let s = store_with_book();
        s.set_entity_override("b", "person:madame", Some(&EntityOverride::Removed), 1).unwrap();
        s.set_entity_override("b", "concept:aura", Some(&EntityOverride::Label("work".into())), 1).unwrap();
        s.set_entity_override("b", "concept:aura", Some(&EntityOverride::Label("place".into())), 2).unwrap();
        let o = s.entity_overrides("b").unwrap();
        assert_eq!(o.len(), 2);
        assert_eq!(o["person:madame"], EntityOverride::Removed);
        assert_eq!(o["concept:aura"], EntityOverride::Label("place".into()));
        s.set_entity_override("b", "person:madame", None, 3).unwrap();
        assert!(!s.entity_overrides("b").unwrap().contains_key("person:madame"));
    }

    #[test]
    fn techniques_and_model_mentions_replace_only_their_own() {
        let mut s = store_with_book();
        let m = |text: &str, label: &str| Mention {
            chapter_index: 1,
            block_id: "b0001".into(),
            start: 0,
            end: 4,
            text: text.into(),
            label: label.into(),
            probability: 0.9,
        };
        s.store_chapter_mentions("b", 1, &[m("Ninon", "person")], "gliner", "l", 1).unwrap();
        s.store_chapter_techniques("b", 1, &[m("Crear misterio", "technique")], "haiku", 2).unwrap();
        s.store_chapter_mentions("b", 1, &[m("París", "place")], "gliner", "l", 3).unwrap();
        let texts: Vec<String> = s.entity_mentions("b").unwrap().into_iter().map(|m| m.text).collect();
        assert_eq!(texts.len(), 2);
        assert!(texts.contains(&"París".to_string()) && texts.contains(&"Crear misterio".to_string()), "{texts:?}");
        assert_eq!(s.technique_chapters_done("b").unwrap(), vec![1]);
    }

    #[test]
    fn haiku_never_writes_over_the_readers_description() {
        let s = store_with_book();
        s.set_entity_description("b", "person:ninon", "De Haiku.", false, 1).unwrap();
        s.set_entity_description("b", "person:ninon", "Otra de Haiku.", false, 2).unwrap();
        assert_eq!(s.entity_descriptions("b").unwrap()["person:ninon"], "Otra de Haiku.");
        s.set_entity_description("b", "person:ninon", "Mía.", true, 3).unwrap();
        s.set_entity_description("b", "person:ninon", "De Haiku otra vez.", false, 4).unwrap();
        assert_eq!(s.entity_descriptions("b").unwrap()["person:ninon"], "Mía.");
    }

    #[test]
    fn kinds_the_reader_adds_have_a_key_without_colons() {
        let s = store_with_book();
        let k = s.add_entity_label("Emoción", "Emotion: a feeling", 1).unwrap();
        assert_eq!(k, "custom-emotion-a-feeling");
        s.add_entity_label("Emociones", "Emotion: a feeling", 2).unwrap();
        s.add_entity_label("Comida", "food", 3).unwrap();
        let names: Vec<String> = s.entity_labels().unwrap().into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["Emociones", "Comida"]);
        s.delete_entity_label(&k).unwrap();
        assert_eq!(s.entity_labels().unwrap().len(), 1);
    }

    #[test]
    fn a_kinds_rules_and_a_description_can_be_changed() {
        let s = store_with_book();
        let none = KindSettings::default();
        assert!(s.entity_kind_settings().unwrap().is_empty());
        s.set_entity_kind_settings("person", &KindSettings { threshold: Some(0.6), min_mentions: None }).unwrap();
        s.set_entity_kind_settings("person", &KindSettings { threshold: Some(0.65), min_mentions: Some(2) }).unwrap();
        s.set_entity_kind_settings("place", &none).unwrap();
        let got = s.entity_kind_settings().unwrap();
        assert_eq!(got["person"], KindSettings { threshold: Some(0.65), min_mentions: Some(2) });
        assert_eq!(got["place"], none);

        s.set_entity_description("b", "person:ninon", "Una cortesana.", true, 1).unwrap();
        s.delete_entity_description("b", "person:ninon").unwrap();
        assert!(s.entity_descriptions("b").unwrap().is_empty());
    }
}
