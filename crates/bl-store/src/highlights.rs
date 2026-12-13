//! Highlights: stretches of a block's text the reader kept.

use std::ops::Range;

use rusqlite::params;

use crate::{Result, Store, reading::new_id};

#[derive(Debug, Clone, PartialEq)]
pub struct Highlight {
    pub id: String,
    pub block_id: String,
    /// Bytes of the block's text.
    pub range: Range<usize>,
    pub text: String,
    pub note: Option<String>,
}

/// A highlight with the chapter it is in (the book's list).
#[derive(Debug, Clone, PartialEq)]
pub struct BookHighlight {
    pub chapter_index: i64,
    pub highlight: Highlight,
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Highlight> {
    Ok(Highlight {
        id: r.get(0)?,
        block_id: r.get(1)?,
        range: r.get::<_, i64>(2)? as usize..r.get::<_, i64>(3)? as usize,
        text: r.get(4)?,
        note: r.get(5)?,
    })
}

impl Store {
    /// A chapter's highlights, in reading order of their blocks' ids.
    pub fn highlights(&self, book_id: &str, chapter: i64) -> Result<Vec<Highlight>> {
        let mut stmt = self.conn().prepare(
            "SELECT id, block_id, start_offset, end_offset, text, note FROM highlights
             WHERE book_id = ?1 AND chapter_index = ?2 ORDER BY block_id, start_offset",
        )?;
        let rows = stmt.query_map(params![book_id, chapter], row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every highlight of a book, in reading order.
    pub fn book_highlights(&self, book_id: &str) -> Result<Vec<BookHighlight>> {
        let mut stmt = self.conn().prepare(
            "SELECT id, block_id, start_offset, end_offset, text, note, chapter_index FROM highlights
             WHERE book_id = ?1 ORDER BY chapter_index, block_id, start_offset",
        )?;
        let rows = stmt.query_map([book_id], |r| Ok(BookHighlight { chapter_index: r.get(6)?, highlight: row(r)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Writes a note on this stretch, highlighting it if it was not yet
    /// (an empty note takes the note away and keeps the highlight).
    #[allow(clippy::too_many_arguments)]
    pub fn set_highlight_note(
        &self,
        book_id: &str,
        chapter: i64,
        block_id: &str,
        range: &Range<usize>,
        text: &str,
        note: &str,
        at: i64,
    ) -> Result<()> {
        let note = Some(note.trim()).filter(|n| !n.is_empty());
        let updated = self.conn().execute(
            "UPDATE highlights SET note = ?6, updated_at = ?7 WHERE book_id = ?1 AND chapter_index = ?2
               AND block_id = ?3 AND start_offset = ?4 AND end_offset = ?5",
            params![book_id, chapter, block_id, range.start as i64, range.end as i64, note, at],
        )?;
        if updated == 0 {
            self.conn().execute(
                "INSERT INTO highlights (id, book_id, chapter_index, block_id, start_offset, end_offset, text, note, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                params![new_id(), book_id, chapter, block_id, range.start as i64, range.end as i64, text, note, at],
            )?;
        }
        Ok(())
    }

    pub fn delete_highlight(&self, id: &str) -> Result<()> {
        self.conn().execute("DELETE FROM highlights WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Highlights exactly this stretch, or takes it back if it already is:
    /// `h` on a sentence. Returns whether it is highlighted now.
    pub fn toggle_highlight(
        &self,
        book_id: &str,
        chapter: i64,
        block_id: &str,
        range: &Range<usize>,
        text: &str,
        at: i64,
    ) -> Result<bool> {
        let removed = self.conn().execute(
            "DELETE FROM highlights WHERE book_id = ?1 AND chapter_index = ?2 AND block_id = ?3
               AND start_offset = ?4 AND end_offset = ?5",
            params![book_id, chapter, block_id, range.start as i64, range.end as i64],
        )?;
        if removed > 0 {
            return Ok(false);
        }
        self.conn().execute(
            "INSERT INTO highlights (id, book_id, chapter_index, block_id, start_offset, end_offset, text, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![new_id(), book_id, chapter, block_id, range.start as i64, range.end as i64, text, at],
        )?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use crate::Store;
    use crate::library::{Book, upsert_book};

    #[test]
    fn a_sentence_toggles_on_and_off() {
        let s = Store::open_in_memory().unwrap();
        upsert_book(
            s.conn(),
            &Book {
                id: "b".into(),
                title: "T".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/b.epub".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 3,
            },
        )
        .unwrap();
        assert!(s.toggle_highlight("b", 1, "b0003", &(4..20), "frase", 1).unwrap());
        assert!(s.toggle_highlight("b", 1, "b0003", &(21..30), "otra", 1).unwrap());
        let got = s.highlights("b", 1).unwrap();
        assert_eq!(got.iter().map(|h| h.range.clone()).collect::<Vec<_>>(), vec![4..20, 21..30]);
        assert!(!s.toggle_highlight("b", 1, "b0003", &(4..20), "frase", 2).unwrap(), "h again takes it back");
        assert_eq!(s.highlights("b", 1).unwrap().len(), 1);
        assert!(s.highlights("b", 2).unwrap().is_empty(), "per chapter");
    }

    #[test]
    fn a_note_highlights_too_and_the_book_lists_them_in_order() {
        let s = Store::open_in_memory().unwrap();
        upsert_book(
            s.conn(),
            &Book {
                id: "b".into(),
                title: "T".into(),
                author: None,
                language: Some("es".into()),
                file_path: "/b.epub".into(),
                cover_path: None,
                added_at: 1,
                last_opened_at: None,
                spine_count: 3,
            },
        )
        .unwrap();
        s.set_highlight_note("b", 2, "b0001", &(0..5), "texto", "  por qué  ", 1).unwrap();
        s.toggle_highlight("b", 1, "b0004", &(3..9), "otra", 1).unwrap();
        let all = s.book_highlights("b").unwrap();
        assert_eq!(all.iter().map(|h| h.chapter_index).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(all[1].highlight.note.as_deref(), Some("por qué"), "a note highlights and is trimmed");
        s.set_highlight_note("b", 2, "b0001", &(0..5), "texto", "", 2).unwrap();
        assert_eq!(s.book_highlights("b").unwrap()[1].highlight.note, None, "an empty note takes it away");
        s.delete_highlight(&all[0].highlight.id).unwrap();
        assert_eq!(s.book_highlights("b").unwrap().len(), 1);
    }
}
