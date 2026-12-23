-- Notes the reader leaves during the exercises: on one (its concept and
-- kind) or on all of them (concept NULL). Each one is also a rule the next
-- exercises follow (rule_id); applied_at is for the tutor that later reads
-- them with the model.
CREATE TABLE study_notes (
  id            TEXT PRIMARY KEY,
  book_id       TEXT,
  concept_id    TEXT,
  exercise_kind TEXT,
  text          TEXT NOT NULL,
  rule_id       TEXT,
  created_at    INTEGER NOT NULL,
  applied_at    INTEGER
) STRICT;
