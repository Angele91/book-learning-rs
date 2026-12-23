-- Search inside books: one row per text block, matched ignoring case and
-- accents. Filled when a book is added, or at its first search.
CREATE VIRTUAL TABLE block_search USING fts5(
  book_id   UNINDEXED,
  chapter   UNINDEXED,
  anchor_id UNINDEXED,
  text,
  tokenize = 'unicode61 remove_diacritics 2'
);

-- A virtual table takes no foreign key: a deleted book takes its rows here.
CREATE TRIGGER books_drop_search AFTER DELETE ON books BEGIN
  DELETE FROM block_search WHERE book_id = old.id;
END;
