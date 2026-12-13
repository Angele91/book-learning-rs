-- The library: one row per imported book, and where the reader left it.
-- Same columns as v1's `books` and `progress`, so `import-v1` copies them as-is.

CREATE TABLE books (
  id             TEXT PRIMARY KEY,
  title          TEXT NOT NULL,
  author         TEXT,
  language       TEXT,
  file_path      TEXT NOT NULL,
  cover_path     TEXT,
  added_at       INTEGER NOT NULL,
  last_opened_at INTEGER,
  spine_count    INTEGER NOT NULL
) STRICT;

CREATE TABLE progress (
  book_id       TEXT PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  block_id      TEXT,
  ratio         REAL NOT NULL DEFAULT 0,
  updated_at    INTEGER NOT NULL
) STRICT;
