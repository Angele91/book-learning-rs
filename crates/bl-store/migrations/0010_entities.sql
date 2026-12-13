-- Entities a local model found in a book: every raw mention, per chapter.
-- Grouping mentions into entities (aliases, thresholds) is computed from
-- these rows, so a better grouping needs no reprocessing.

-- A chapter the detector has finished, and with which model and labels.
CREATE TABLE entity_chapters (
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  model         TEXT NOT NULL,
  labels        TEXT NOT NULL,
  done_at       INTEGER NOT NULL,
  PRIMARY KEY (book_id, chapter_index)
) STRICT;

-- One span of one block's text. Offsets are bytes of the block's text, as in
-- `highlights`. `label` is the internal label key (`person`, `place`…).
CREATE TABLE entity_mentions (
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  block_id      TEXT NOT NULL,
  start_offset  INTEGER NOT NULL,
  end_offset    INTEGER NOT NULL,
  text          TEXT NOT NULL,
  label         TEXT NOT NULL,
  probability   REAL NOT NULL
) STRICT;

CREATE INDEX idx_entity_mentions_chapter ON entity_mentions(book_id, chapter_index);
