-- Highlights: a stretch of one block's text, the shape of v1's table so its
-- rows can be imported. Offsets are bytes of the block's text in this app (v1 kept
-- UTF-16 units; an import converts them).
CREATE TABLE highlights (
  id            TEXT PRIMARY KEY,
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  block_id      TEXT NOT NULL,
  start_offset  INTEGER NOT NULL,
  end_offset    INTEGER NOT NULL,
  text          TEXT NOT NULL,
  color         TEXT NOT NULL DEFAULT 'yellow',
  note          TEXT,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
) STRICT;

CREATE INDEX idx_highlights_chapter ON highlights(book_id, chapter_index);
