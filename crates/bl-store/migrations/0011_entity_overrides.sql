-- The reader's corrections to the entities of a book: another type, or
-- removed as a false positive. Kept apart from what the model found, and
-- they win over it, also after the book is processed again.
CREATE TABLE entity_overrides (
  book_id    TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  -- The entity's key as grouped from the model's mentions (`person:ninon`).
  entity_key TEXT NOT NULL,
  -- The type the reader gave it; NULL: removed.
  label      TEXT,
  at         INTEGER NOT NULL,
  PRIMARY KEY (book_id, entity_key)
) STRICT;
