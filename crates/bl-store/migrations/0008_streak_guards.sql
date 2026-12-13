-- Days the reader kept the streak through without reading (one a week).
CREATE TABLE streak_guards (
  day_key TEXT PRIMARY KEY,
  at      INTEGER NOT NULL
) STRICT;
