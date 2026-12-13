-- When a book was finished, and the reader's settings as JSON values (same
-- shape as v1's, so `import-v1` copies them as-is).

CREATE TABLE book_finished (
  book_id     TEXT PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
  finished_at INTEGER NOT NULL
) STRICT;

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) STRICT;
