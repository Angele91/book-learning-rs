-- How reading is measured: sessions (one per stretch of reading), what was on
-- screen, sittings, rests, chapters marked read and stretches skipped. Same
-- columns as v1, so `import-v1` copies rows as they are.

CREATE TABLE reading_sessions (
  id            TEXT PRIMARY KEY,
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  started_at    INTEGER NOT NULL,
  ended_at      INTEGER NOT NULL,
  -- Accumulated from ticks; always <= ended_at - started_at.
  active_ms     INTEGER NOT NULL,
  -- The part of active_ms with the voice running.
  listened_ms   INTEGER NOT NULL DEFAULT 0,
  -- Characters that passed in front of the reader (speed), and of those, the
  -- ones never seen before in this book (progress). UTF-16 units, as v1.
  chars_seen    INTEGER NOT NULL DEFAULT 0,
  chars_new     INTEGER NOT NULL DEFAULT 0,
  blocks_seen   INTEGER NOT NULL DEFAULT 0,
  mode          TEXT NOT NULL DEFAULT 'paged',
  page_turns    INTEGER NOT NULL DEFAULT 0,
  marks_made    INTEGER NOT NULL DEFAULT 0,
  -- Minutes EAST of UTC (-getTimezoneOffset()), per session.
  tz_offset_min INTEGER NOT NULL,
  finished      INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX reading_sessions_book ON reading_sessions(book_id, started_at);

CREATE TABLE reading_seen (
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  anchor_id     TEXT NOT NULL,
  first_seen_at INTEGER NOT NULL,
  last_seen_at  INTEGER NOT NULL,
  times         INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (book_id, chapter_index, anchor_id)
) STRICT;

CREATE TABLE sittings (
  id            TEXT PRIMARY KEY,
  started_at    INTEGER NOT NULL,
  ended_at      INTEGER NOT NULL,
  active_ms     INTEGER NOT NULL DEFAULT 0,
  planned_ms    INTEGER NOT NULL DEFAULT 0,
  target_ms     INTEGER NOT NULL DEFAULT 0,
  extensions    INTEGER NOT NULL DEFAULT 0,
  rests         INTEGER NOT NULL DEFAULT 0,
  -- 'open' | 'done' | 'left' | 'short'
  outcome       TEXT NOT NULL DEFAULT 'open',
  book_id       TEXT,
  tz_offset_min INTEGER NOT NULL
) STRICT;

CREATE TABLE reading_rests (
  id            TEXT PRIMARY KEY,
  book_id       TEXT NOT NULL,
  at            INTEGER NOT NULL,
  tz_offset_min INTEGER NOT NULL,
  active_ms     INTEGER NOT NULL
) STRICT;

-- '' as anchor_id is the whole file (a book without a written index).
CREATE TABLE chapter_read (
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  anchor_id     TEXT NOT NULL DEFAULT '',
  marked_at     INTEGER NOT NULL,
  PRIMARY KEY (book_id, chapter_index, anchor_id)
) STRICT;

CREATE TABLE skip_units (
  book_id         TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index   INTEGER NOT NULL,
  anchor_id       TEXT NOT NULL DEFAULT '',
  start_anchor_id TEXT NOT NULL DEFAULT '',
  end_anchor_id   TEXT NOT NULL DEFAULT '',
  chars           INTEGER NOT NULL DEFAULT 0,
  skipped_at      INTEGER NOT NULL,
  PRIMARY KEY (book_id, chapter_index, anchor_id)
) STRICT;
