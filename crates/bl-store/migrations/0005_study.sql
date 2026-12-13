-- Study (docs/exercises.md §3). Every exercise row passed both filters.

CREATE TABLE concepts (
  id            TEXT PRIMARY KEY,
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  -- The stretch it was written from: a section's anchor, or '' for the file.
  unit_key      TEXT NOT NULL DEFAULT '',
  anchor_id     TEXT NOT NULL,
  -- The idea: the answer of every exercise.
  claim         TEXT NOT NULL,
  -- The book's example, shown only after answering.
  context       TEXT,
  topic         TEXT NOT NULL,
  source_quote  TEXT NOT NULL DEFAULT '',
  importance    INTEGER NOT NULL DEFAULT 2,
  tier          TEXT NOT NULL DEFAULT 'recognise',
  state         TEXT NOT NULL DEFAULT 'new',
  streak        INTEGER NOT NULL DEFAULT 0,
  due_at        INTEGER NOT NULL,
  interval_days REAL NOT NULL DEFAULT 0,
  ease          REAL NOT NULL DEFAULT 2.5,
  lapses        INTEGER NOT NULL DEFAULT 0,
  reps          INTEGER NOT NULL DEFAULT 0,
  suspended     INTEGER NOT NULL DEFAULT 0,
  -- Why the judge or the reader set it aside.
  suspend_reason TEXT,
  -- Seen by the judge (generated ones are; v1's are judged when first due).
  judged        INTEGER NOT NULL DEFAULT 0,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
) STRICT;
CREATE INDEX concepts_due ON concepts(suspended, due_at);
CREATE INDEX concepts_book ON concepts(book_id, chapter_index);

CREATE TABLE exercises (
  id             TEXT PRIMARY KEY,
  concept_id     TEXT NOT NULL REFERENCES concepts(id) ON DELETE CASCADE,
  -- 'tf': prompt is the false statement, the claim is the true one.
  -- 'recall': prompt is the question, the claim is the answer.
  kind           TEXT NOT NULL,
  prompt         TEXT NOT NULL,
  prompt_version INTEGER NOT NULL,
  rejected_at    INTEGER,
  created_at     INTEGER NOT NULL
) STRICT;
CREATE INDEX exercises_concept ON exercises(concept_id, kind);

CREATE TABLE attempts (
  id           TEXT PRIMARY KEY,
  concept_id   TEXT NOT NULL,
  exercise_id  TEXT,
  kind         TEXT NOT NULL,
  -- tf: whether the statement shown was the true one.
  shown_true   INTEGER,
  response     TEXT,
  grade        TEXT NOT NULL,
  model_grade  TEXT,
  marking_json TEXT,
  elapsed_ms   INTEGER,
  answered_at  INTEGER NOT NULL
) STRICT;
CREATE INDEX attempts_day ON attempts(answered_at);

CREATE TABLE rules (
  id         TEXT PRIMARY KEY,
  book_id    TEXT,
  text       TEXT NOT NULL,
  norm       TEXT NOT NULL,
  hits       INTEGER NOT NULL DEFAULT 1,
  active     INTEGER NOT NULL DEFAULT 1,
  as_check   INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
) STRICT;

CREATE TABLE rejections (
  id          TEXT PRIMARY KEY,
  exercise_id TEXT NOT NULL,
  concept_id  TEXT NOT NULL,
  reason      TEXT,
  rule_id     TEXT,
  rejected_at INTEGER NOT NULL
) STRICT;

CREATE TABLE gen_failures (
  id         TEXT PRIMARY KEY,
  concept_id TEXT,
  book_id    TEXT NOT NULL,
  kind       TEXT NOT NULL,
  -- 'code' | 'judge'
  stage      TEXT NOT NULL,
  reason     TEXT NOT NULL,
  at         INTEGER NOT NULL
) STRICT;

-- A stretch whose concepts were written: generation happens once per stretch.
CREATE TABLE units_studied (
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  unit_key      TEXT NOT NULL,
  concepts      INTEGER NOT NULL,
  generated_at  INTEGER NOT NULL,
  PRIMARY KEY (book_id, chapter_index, unit_key)
) STRICT;
