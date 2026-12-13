-- XP paid for each answer (v1's study_rewards).
CREATE TABLE rewards (
  attempt_id TEXT PRIMARY KEY,
  xp         INTEGER NOT NULL,
  multiplier REAL NOT NULL DEFAULT 1,
  combo      INTEGER NOT NULL DEFAULT 0,
  critical   INTEGER NOT NULL DEFAULT 0,
  earned_at  INTEGER NOT NULL
) STRICT;
