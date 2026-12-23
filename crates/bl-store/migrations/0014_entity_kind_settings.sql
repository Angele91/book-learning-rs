-- The reader's changes to a kind's rules, for every book: the mean
-- probability its entities need to be drawn, and how many mentions. NULL
-- keeps the built-in value.
CREATE TABLE entity_kind_settings (
  kind_key     TEXT PRIMARY KEY,
  threshold    REAL,
  min_mentions INTEGER
) STRICT;
