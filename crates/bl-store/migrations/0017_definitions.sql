-- What Claude said a word means in a sentence of a book, so it is asked once.
-- A NULL lemma: it said it did not know the word.
CREATE TABLE definitions (
  book_id        TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  sentence       TEXT NOT NULL,
  word           TEXT NOT NULL,
  lemma          TEXT,
  part_of_speech TEXT,
  definition     TEXT,
  in_context     TEXT,
  created_at     INTEGER NOT NULL,
  PRIMARY KEY (book_id, sentence, word)
);
