-- What Haiku writes about a book's entities: the techniques each chapter
-- teaches (stored as mentions, one per quote found in the text) and a short
-- description of each entity.

-- Who found a mention: the local model ('model') or Haiku ('haiku', the
-- techniques). Each one replaces only its own mentions of a chapter.
ALTER TABLE entity_mentions ADD COLUMN source TEXT NOT NULL DEFAULT 'model';

-- A chapter whose techniques Haiku has written, and with which model.
CREATE TABLE entity_technique_chapters (
  book_id       TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  chapter_index INTEGER NOT NULL,
  model         TEXT NOT NULL,
  done_at       INTEGER NOT NULL,
  PRIMARY KEY (book_id, chapter_index)
) STRICT;

-- One entity's description. `source` 'haiku' is written again when asked;
-- 'reader' (edited by hand) never is.
CREATE TABLE entity_descriptions (
  book_id    TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
  entity_key TEXT NOT NULL,
  text       TEXT NOT NULL,
  source     TEXT NOT NULL,
  at         INTEGER NOT NULL,
  PRIMARY KEY (book_id, entity_key)
) STRICT;
