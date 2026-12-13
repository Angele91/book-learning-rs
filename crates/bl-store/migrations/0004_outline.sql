-- The index a model wrote for a book whose own contents were unusable (v1's
-- tables), and the jobs that call a model.

CREATE TABLE book_outline_meta (
  book_id        TEXT PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
  generated_at   INTEGER NOT NULL,
  prompt_version INTEGER NOT NULL,
  model          TEXT NOT NULL DEFAULT ''
) STRICT;

CREATE TABLE book_outline (
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  ord           INTEGER NOT NULL,
  chapter_index INTEGER NOT NULL,
  anchor_id     TEXT NOT NULL,
  label         TEXT NOT NULL,
  depth         INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (book_id, ord)
) STRICT;

-- One row per model call the reader asked for. No backfills: a job exists
-- only because the reader pressed something.
CREATE TABLE jobs (
  id         TEXT PRIMARY KEY,
  kind       TEXT NOT NULL,
  book_id    TEXT,
  -- 'running' | 'done' | 'failed'
  status     TEXT NOT NULL,
  attempts   INTEGER NOT NULL DEFAULT 1,
  error      TEXT,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
) STRICT;
