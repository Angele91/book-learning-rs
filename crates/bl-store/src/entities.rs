//! Raw entity mentions a local model found, stored per chapter.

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
                "DELETE FROM entity_mentions WHERE book_id = ?1 AND chapter_index = ?2",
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
}
