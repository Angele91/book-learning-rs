-- Kinds of entity the reader added: another text label for the local
-- model. Adding or removing one makes every chapter be processed again.
CREATE TABLE entity_labels (
  -- Stored with each mention; never contains ':' (entity keys are
  -- `label:words`).
  key        TEXT PRIMARY KEY,
  -- What the reader sees.
  name       TEXT NOT NULL,
  -- What the model is asked for.
  prompt     TEXT NOT NULL,
  created_at INTEGER NOT NULL
) STRICT;
