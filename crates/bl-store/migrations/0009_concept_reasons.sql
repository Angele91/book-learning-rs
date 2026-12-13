-- Why an idea holds, as the book argues it: one plain sentence shown with
-- the idea once the reader has answered. A table of its own so that ideas
-- written before it simply have none until a pass writes it.
CREATE TABLE concept_reasons (
  concept_id     TEXT PRIMARY KEY REFERENCES concepts(id) ON DELETE CASCADE,
  reason         TEXT NOT NULL,
  prompt_version INTEGER NOT NULL,
  created_at     INTEGER NOT NULL
) STRICT;
