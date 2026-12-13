//! Books, where the reader is in each, which are finished, and settings.

use rusqlite::{Connection, OptionalExtension, params};

use crate::{Result, Store};

#[derive(Debug, Clone, PartialEq)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub language: Option<String>,
    pub file_path: String,
    pub cover_path: Option<String>,
    pub added_at: i64,
    pub last_opened_at: Option<i64>,
    pub spine_count: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Progress {
    pub chapter_index: i64,
    /// The anchor (`b0012`) of the paragraph at the top of the page.
    pub block_id: Option<String>,
    /// How far through the chapter, 0..1.
    pub ratio: f64,
    pub updated_at: i64,
}

/// A book as the library screen shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryEntry {
    pub book: Book,
    pub progress: Option<Progress>,
    pub finished_at: Option<i64>,
}

fn book_from(r: &rusqlite::Row<'_>) -> rusqlite::Result<Book> {
    Ok(Book {
        id: r.get("id")?,
        title: r.get("title")?,
        author: r.get("author")?,
        language: r.get("language")?,
        file_path: r.get("file_path")?,
        cover_path: r.get("cover_path")?,
        added_at: r.get("added_at")?,
        last_opened_at: r.get("last_opened_at")?,
        spine_count: r.get("spine_count")?,
    })
}

/// Inserts or replaces a book (by id).
pub fn upsert_book(c: &Connection, b: &Book) -> Result<()> {
    c.execute(
        "INSERT INTO books (id, title, author, language, file_path, cover_path, added_at, last_opened_at, spine_count)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(id) DO UPDATE SET title = ?2, author = ?3, language = ?4, file_path = ?5,
           cover_path = ?6, added_at = ?7, last_opened_at = ?8, spine_count = ?9",
        params![
            b.id,
            b.title,
            b.author,
            b.language,
            b.file_path,
            b.cover_path,
            b.added_at,
            b.last_opened_at,
            b.spine_count
        ],
    )?;
    Ok(())
}

/// Stores progress unless what is stored is newer.
pub fn put_progress_if_newer(c: &Connection, book_id: &str, p: &Progress) -> Result<bool> {
    let changed = c.execute(
        "INSERT INTO progress (book_id, chapter_index, block_id, ratio, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(book_id) DO UPDATE SET chapter_index = ?2, block_id = ?3, ratio = ?4, updated_at = ?5
         WHERE excluded.updated_at > progress.updated_at",
        params![book_id, p.chapter_index, p.block_id, p.ratio, p.updated_at],
    )?;
    Ok(changed > 0)
}

/// Marks a book finished, keeping the first date it was.
pub fn put_finished(c: &Connection, book_id: &str, at: i64) -> Result<()> {
    c.execute(
        "INSERT INTO book_finished (book_id, finished_at) VALUES (?1, ?2)
         ON CONFLICT(book_id) DO UPDATE SET finished_at = MIN(finished_at, ?2)",
        params![book_id, at],
    )?;
    Ok(())
}

pub fn put_setting(c: &Connection, key: &str, json: &str) -> Result<()> {
    c.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = ?2",
        params![key, json],
    )?;
    Ok(())
}

impl Store {
    /// Every book with its progress, most recently read first, then by title.
    pub fn library(&self) -> Result<Vec<LibraryEntry>> {
        let mut stmt = self.conn().prepare(
            "SELECT b.*, p.chapter_index, p.block_id, p.ratio, p.updated_at, f.finished_at
             FROM books b
             LEFT JOIN progress p ON p.book_id = b.id
             LEFT JOIN book_finished f ON f.book_id = b.id
             ORDER BY COALESCE(p.updated_at, b.last_opened_at, b.added_at) DESC, b.title",
        )?;
        let rows = stmt.query_map([], |r| {
            let progress = match r.get::<_, Option<i64>>("updated_at")? {
                Some(updated_at) => Some(Progress {
                    chapter_index: r.get("chapter_index")?,
                    block_id: r.get("block_id")?,
                    ratio: r.get("ratio")?,
                    updated_at,
                }),
                None => None,
            };
            Ok(LibraryEntry {
                book: book_from(r)?,
                progress,
                finished_at: r.get("finished_at")?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn book(&self, id: &str) -> Result<Option<Book>> {
        Ok(self
            .conn()
            .query_row("SELECT * FROM books WHERE id = ?1", [id], book_from)
            .optional()?)
    }

    pub fn progress(&self, book_id: &str) -> Result<Option<Progress>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT chapter_index, block_id, ratio, updated_at FROM progress WHERE book_id = ?1",
                [book_id],
                |r| {
                    Ok(Progress {
                        chapter_index: r.get(0)?,
                        block_id: r.get(1)?,
                        ratio: r.get(2)?,
                        updated_at: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Records where the reader is (always: this is the reader moving).
    pub fn set_progress(&self, book_id: &str, p: &Progress) -> Result<()> {
        put_progress_if_newer(self.conn(), book_id, p)?;
        Ok(())
    }

    pub fn touch_book(&self, book_id: &str, at: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE books SET last_opened_at = ?2 WHERE id = ?1",
            params![book_id, at],
        )?;
        Ok(())
    }

    /// Stores a setting's JSON value (v1's keys).
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Marks a book finished or not: the reader's call, never inferred.
    pub fn set_finished(&self, book_id: &str, finished: bool, at: i64) -> Result<()> {
        if finished {
            put_finished(self.conn(), book_id, at)
        } else {
            self.conn().execute("DELETE FROM book_finished WHERE book_id = ?1", [book_id])?;
            Ok(())
        }
    }

    /// A setting's JSON value.
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(id: &str, title: &str) -> Book {
        Book {
            id: id.into(),
            title: title.into(),
            author: Some("A".into()),
            language: Some("es".into()),
            file_path: format!("/b/{id}.epub"),
            cover_path: None,
            added_at: 1,
            last_opened_at: None,
            spine_count: 10,
        }
    }

    fn progress(chapter: i64, at: i64) -> Progress {
        Progress {
            chapter_index: chapter,
            block_id: Some("b0001".into()),
            ratio: 0.5,
            updated_at: at,
        }
    }

    #[test]
    fn older_progress_never_overwrites_newer() {
        let s = Store::open_in_memory().unwrap();
        upsert_book(s.conn(), &book("x", "X")).unwrap();
        assert!(put_progress_if_newer(s.conn(), "x", &progress(3, 100)).unwrap());
        assert!(!put_progress_if_newer(s.conn(), "x", &progress(1, 50)).unwrap());
        assert_eq!(s.progress("x").unwrap().unwrap().chapter_index, 3);
        assert!(put_progress_if_newer(s.conn(), "x", &progress(5, 200)).unwrap());
        assert_eq!(s.progress("x").unwrap().unwrap().chapter_index, 5);
    }

    #[test]
    fn finished_keeps_the_first_date() {
        let s = Store::open_in_memory().unwrap();
        upsert_book(s.conn(), &book("x", "X")).unwrap();
        put_finished(s.conn(), "x", 500).unwrap();
        put_finished(s.conn(), "x", 300).unwrap();
        put_finished(s.conn(), "x", 900).unwrap();
        assert_eq!(s.library().unwrap()[0].finished_at, Some(300));
    }

    #[test]
    fn library_lists_most_recently_read_first() {
        let s = Store::open_in_memory().unwrap();
        for (id, title) in [("a", "Alfa"), ("b", "Beta"), ("c", "Gamma")] {
            upsert_book(s.conn(), &book(id, title)).unwrap();
        }
        put_progress_if_newer(s.conn(), "b", &progress(1, 900)).unwrap();
        put_progress_if_newer(s.conn(), "c", &progress(1, 500)).unwrap();
        let order: Vec<_> = s.library().unwrap().into_iter().map(|e| e.book.id).collect();
        assert_eq!(order, vec!["b", "c", "a"]);
    }

    #[test]
    fn settings_round_trip() {
        let s = Store::open_in_memory().unwrap();
        put_setting(s.conn(), "fontSize", "25").unwrap();
        put_setting(s.conn(), "fontSize", "22").unwrap();
        assert_eq!(s.setting("fontSize").unwrap().as_deref(), Some("22"));
        assert_eq!(s.setting("none").unwrap(), None);
    }
}
