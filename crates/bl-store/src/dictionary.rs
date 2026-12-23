//! Definitions already asked for.

use bl_core::dictionary::Definition;
use rusqlite::{OptionalExtension, params};

use crate::{Result, Store};

impl Store {
    /// What was answered for `word` in `sentence`: `None` if never asked,
    /// `Some(None)` if the answer was that the word is not known.
    pub fn definition(&self, book_id: &str, sentence: &str, word: &str) -> Result<Option<Option<Definition>>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT lemma, part_of_speech, definition, in_context FROM definitions
                 WHERE book_id = ?1 AND sentence = ?2 AND word = ?3",
                params![book_id, sentence, word],
                |r| {
                    let Some(lemma) = r.get::<_, Option<String>>(0)? else { return Ok(None) };
                    Ok(Some(Definition { lemma, part_of_speech: r.get(1)?, definition: r.get(2)?, in_context: r.get(3)? }))
                },
            )
            .optional()?)
    }

    pub fn save_definition(&self, book_id: &str, sentence: &str, word: &str, found: Option<&Definition>, at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT OR REPLACE INTO definitions
             (book_id, sentence, word, lemma, part_of_speech, definition, in_context, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                book_id,
                sentence,
                word,
                found.map(|d| &d.lemma),
                found.map(|d| &d.part_of_speech),
                found.map(|d| &d.definition),
                found.and_then(|d| d.in_context.as_ref()),
                at
            ],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use bl_core::dictionary::Definition;

    use crate::Store;
    use crate::library::{Book, upsert_book};

    #[test]
    fn a_cached_definition_is_returned_without_another_lookup() {
        let s = Store::open_in_memory().unwrap();
        let book = Book {
            id: "b".into(),
            title: "T".into(),
            author: None,
            language: None,
            file_path: "/x.epub".into(),
            cover_path: None,
            added_at: 1,
            last_opened_at: None,
            spine_count: 1,
        };
        upsert_book(s.conn(), &book).unwrap();
        let mut asked = 0;
        let mut look = |word: &str, answer: Option<Definition>| {
            if let Some(cached) = s.definition("b", "Un rocín flaco.", word).unwrap() {
                return cached;
            }
            asked += 1;
            s.save_definition("b", "Un rocín flaco.", word, answer.as_ref(), 1).unwrap();
            answer
        };
        let d = Definition { lemma: "rocín".into(), part_of_speech: "sustantivo".into(), definition: "Caballo.".into(), in_context: None };
        assert_eq!(look("rocín", Some(d.clone())), Some(d.clone()));
        assert_eq!(look("rocín", None), Some(d));
        assert_eq!(look("flaco", None), None);
        assert_eq!(look("flaco", None), None, "«not known» is remembered too");
        assert_eq!(asked, 2);
    }
}
