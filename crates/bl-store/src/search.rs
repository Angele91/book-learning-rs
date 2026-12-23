//! Full-text search over books' blocks (FTS5).

use std::ops::Range;

use rusqlite::params;

use crate::{Result, Store};

/// A block that matches a query.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockHit {
    pub book_id: String,
    pub chapter: i64,
    pub anchor_id: String,
    pub text: String,
    /// Where the query is in `text` (bytes).
    pub matches: Vec<Range<usize>>,
}

/// Marks FTS5 puts around a match; control characters, which XML text lacks.
const OPEN: char = '\u{1}';
const CLOSE: char = '\u{2}';

impl Store {
    /// Replaces a book's rows: (chapter, anchor id, text), in reading order.
    pub fn index_blocks(&self, book_id: &str, blocks: &[(i64, String, String)]) -> Result<()> {
        let tx = self.conn().unchecked_transaction()?;
        tx.execute("DELETE FROM block_search WHERE book_id = ?1", [book_id])?;
        let mut insert = tx.prepare("INSERT INTO block_search (book_id, chapter, anchor_id, text) VALUES (?1, ?2, ?3, ?4)")?;
        for (chapter, anchor, text) in blocks {
            insert.execute(params![book_id, chapter, anchor, text])?;
        }
        drop(insert);
        tx.commit()?;
        Ok(())
    }

    pub fn has_search_index(&self, book_id: &str) -> Result<bool> {
        Ok(self
            .conn()
            .query_row("SELECT EXISTS (SELECT 1 FROM block_search WHERE book_id = ?1)", [book_id], |r| r.get(0))?)
    }

    /// The blocks holding `query` as a phrase (its last word may be the start
    /// of a longer one), ignoring case and accents, in reading order; in one
    /// book, or in all with `None`.
    pub fn search_blocks(&self, query: &str, book_id: Option<&str>, limit: usize) -> Result<Vec<BlockHit>> {
        if !query.chars().any(char::is_alphanumeric) {
            return Ok(Vec::new());
        }
        // Quoted, so nothing typed is read as FTS5 syntax.
        let phrase = format!("\"{}\"*", query.replace('"', "\"\""));
        let mut stmt = self.conn().prepare(
            "SELECT book_id, chapter, anchor_id, text, highlight(block_search, 3, ?4, ?5) FROM block_search
             WHERE block_search MATCH ?1 AND (?2 IS NULL OR book_id = ?2)
             ORDER BY book_id, chapter, rowid LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![phrase, book_id, limit as i64, OPEN.to_string(), CLOSE.to_string()], |r| {
            Ok(BlockHit {
                book_id: r.get(0)?,
                chapter: r.get(1)?,
                anchor_id: r.get(2)?,
                text: r.get(3)?,
                matches: ranges(&r.get::<_, String>(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

/// The marked stretches, as byte ranges of the text without the marks.
fn ranges(marked: &str) -> Vec<Range<usize>> {
    let (mut out, mut at, mut start) = (Vec::new(), 0, 0);
    for c in marked.chars() {
        match c {
            OPEN => start = at,
            CLOSE => out.push(start..at),
            _ => at += c.len_utf8(),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::Store;

    #[test]
    fn finds_ignoring_case_and_accents_and_says_where() {
        let s = Store::open_in_memory().unwrap();
        let block = |c: i64, a: &str, t: &str| (c, a.to_string(), t.to_string());
        s.index_blocks("b", &[block(0, "b0000", "Un rocín flaco y galgo corredor."), block(1, "b0000", "Nada aquí.")])
            .unwrap();
        s.index_blocks("other", &[block(0, "b0003", "Otro ROCÍN.")]).unwrap();
        assert!(s.has_search_index("b").unwrap());
        assert!(!s.has_search_index("none").unwrap());

        let hits = s.search_blocks("ROCIN fla", Some("b"), 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].chapter, hits[0].anchor_id.as_str()), (0, "b0000"));
        assert_eq!(&hits[0].text[hits[0].matches[0].clone()], "rocín flaco");
        assert_eq!(s.search_blocks("rocin", None, 10).unwrap().len(), 2, "every book");
        assert!(s.search_blocks("flaco rocin", Some("b"), 10).unwrap().is_empty(), "a phrase");
        for odd in ["", "\"", "¿?", "a\"b AND (", "rocin*"] {
            s.search_blocks(odd, None, 10).unwrap();
        }

        // Indexing again replaces; deleting the book drops its rows.
        s.index_blocks("b", &[block(0, "b0000", "Sancho.")]).unwrap();
        assert!(s.search_blocks("rocin", Some("b"), 10).unwrap().is_empty());
        s.conn()
            .execute("INSERT INTO books (id, title, file_path, added_at, spine_count) VALUES ('b', 'T', '/x', 1, 1)", [])
            .unwrap();
        s.conn().execute("DELETE FROM books WHERE id = 'b'", []).unwrap();
        assert!(!s.has_search_index("b").unwrap());
    }
}
