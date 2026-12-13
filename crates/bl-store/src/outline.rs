//! Stored generated indexes, and the jobs that produce them.

use rusqlite::params;

use crate::{Result, Store, reading::new_id};

#[derive(Debug, Clone, PartialEq)]
pub struct OutlineEntry {
    pub chapter_index: i64,
    pub anchor_id: String,
    pub label: String,
    pub depth: i64,
}

impl Store {
    /// The generated index of a book, in order (empty if it has none).
    pub fn outline(&self, book_id: &str) -> Result<Vec<OutlineEntry>> {
        let mut stmt = self.conn().prepare(
            "SELECT chapter_index, anchor_id, label, depth FROM book_outline WHERE book_id = ?1 ORDER BY ord",
        )?;
        let rows = stmt.query_map([book_id], |r| {
            Ok(OutlineEntry {
                chapter_index: r.get(0)?,
                anchor_id: r.get(1)?,
                label: r.get(2)?,
                depth: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Replaces a book's index in one transaction.
    pub fn replace_outline(
        &mut self,
        book_id: &str,
        entries: &[OutlineEntry],
        at: i64,
        prompt_version: i64,
        model: &str,
    ) -> Result<()> {
        self.transaction(|c| {
            c.execute("DELETE FROM book_outline WHERE book_id = ?1", [book_id])?;
            for (ord, e) in entries.iter().enumerate() {
                c.execute(
                    "INSERT INTO book_outline (book_id, ord, chapter_index, anchor_id, label, depth) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![book_id, ord as i64, e.chapter_index, e.anchor_id, e.label, e.depth],
                )?;
            }
            c.execute(
                "INSERT INTO book_outline_meta (book_id, generated_at, prompt_version, model) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(book_id) DO UPDATE SET generated_at = ?2, prompt_version = ?3, model = ?4",
                params![book_id, at, prompt_version, model],
            )?;
            Ok(())
        })
    }

    pub fn start_job(&self, kind: &str, book_id: Option<&str>, at: i64) -> Result<String> {
        let id = new_id();
        self.conn().execute(
            "INSERT INTO jobs (id, kind, book_id, status, created_at, updated_at) VALUES (?1, ?2, ?3, 'running', ?4, ?4)",
            params![id, kind, book_id, at],
        )?;
        Ok(id)
    }

    pub fn finish_job(&self, id: &str, error: Option<&str>, at: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE jobs SET status = ?2, error = ?3, updated_at = ?4 WHERE id = ?1",
            params![id, if error.is_some() { "failed" } else { "done" }, error, at],
        )?;
        Ok(())
    }

    /// Jobs left `running` by an app that quit mid-call: they failed.
    pub fn fail_abandoned_jobs(&self, at: i64) -> Result<usize> {
        Ok(self.conn().execute(
            "UPDATE jobs SET status = 'failed', error = 'the app closed while it ran', updated_at = ?1 WHERE status = 'running'",
            [at],
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Book, upsert_book};

    #[test]
    fn an_index_is_replaced_whole_and_kept_in_order() {
        let mut s = Store::open_in_memory().unwrap();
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
        let e = |n: i64, l: &str| OutlineEntry {
            chapter_index: n,
            anchor_id: "b0000".into(),
            label: l.into(),
            depth: 0,
        };
        s.replace_outline("b", &[e(0, "A"), e(1, "B"), e(2, "C")], 1, 2, "m").unwrap();
        s.replace_outline("b", &[e(2, "Z"), e(0, "Y")], 2, 2, "m").unwrap();
        let labels: Vec<String> = s.outline("b").unwrap().into_iter().map(|e| e.label).collect();
        assert_eq!(labels, vec!["Z", "Y"]);
    }

    #[test]
    fn jobs_finish_or_are_failed_when_abandoned() {
        let s = Store::open_in_memory().unwrap();
        let a = s.start_job("outline", None, 1).unwrap();
        let _b = s.start_job("outline", None, 1).unwrap();
        s.finish_job(&a, None, 2).unwrap();
        assert_eq!(s.fail_abandoned_jobs(3).unwrap(), 1);
    }
}
