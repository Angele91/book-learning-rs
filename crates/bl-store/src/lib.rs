//! SQLite storage: migrations and repositories.
//!
//! The schema is a numbered list of SQL files in `migrations/`, applied in
//! order, each in its own transaction, with SQLite's `user_version` recording
//! the last one applied. They only ever move forward, and a database built
//! from zero must end up identical to one that was migrated step by step: the
//! tests check both.

use std::path::Path;

use rusqlite::Connection;

/// Every migration, in order. The number is the `user_version` it leaves.
/// Add new files at the end; never edit or renumber one that has shipped.
pub const MIGRATIONS: &[(u32, &str)] = &[
    (1, include_str!("../migrations/0001_books.sql")),
    (2, include_str!("../migrations/0002_finished_settings.sql")),
    (3, include_str!("../migrations/0003_reading.sql")),
    (4, include_str!("../migrations/0004_outline.sql")),
    (5, include_str!("../migrations/0005_study.sql")),
    (6, include_str!("../migrations/0006_rewards.sql")),
    (7, include_str!("../migrations/0007_highlights.sql")),
    (8, include_str!("../migrations/0008_streak_guards.sql")),
    (9, include_str!("../migrations/0009_concept_reasons.sql")),
    (10, include_str!("../migrations/0010_entities.sql")),
    (11, include_str!("../migrations/0011_entity_overrides.sql")),
    (12, include_str!("../migrations/0012_entity_writing.sql")),
    (13, include_str!("../migrations/0013_entity_labels.sql")),
    (14, include_str!("../migrations/0014_entity_kind_settings.sql")),
    (15, include_str!("../migrations/0015_study_notes.sql")),
    (16, include_str!("../migrations/0016_search.sql")),
    (17, include_str!("../migrations/0017_definitions.sql")),
];

pub mod dictionary;
pub mod entities;
pub mod highlights;
pub mod library;
pub mod outline;
pub mod reading;
pub mod search;
pub mod study;
pub use library::{Book, LibraryEntry, Progress};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("database is at version {found}, newer than this build ({known})")]
    TooNew { found: u32, known: u32 },
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// An open library database.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Opens (creating if needed) the database at `path` and brings it up to date.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    /// An in-memory database, for tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        // WAL lets the UI read while a job writes. In-memory databases ignore it.
        conn.pragma_update(None, "journal_mode", "wal")?;
        conn.pragma_update(None, "synchronous", "normal")?;
        let mut store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    /// The `user_version` the database is at.
    pub fn version(&self) -> Result<u32> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?)
    }

    fn migrate(&mut self) -> Result<()> {
        let current = self.version()?;
        let known = MIGRATIONS.last().map_or(0, |(n, _)| *n);
        if current > known {
            return Err(StoreError::TooNew { found: current, known });
        }
        for (number, sql) in MIGRATIONS.iter().filter(|(n, _)| *n > current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", number)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// The database file (another thread opens its own connection to it).
    pub fn path(&self) -> Option<std::path::PathBuf> {
        self.conn.path().filter(|p| !p.is_empty()).map(std::path::PathBuf::from)
    }

    /// The raw connection, for repositories and tests.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Runs `f` in one transaction: all of it lands, or none of it.
    pub fn transaction<T>(&mut self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let tx = self.conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `name`, `type` and SQL of every schema object, sorted: two databases
    /// with the same dump have the same schema.
    fn schema(store: &Store) -> Vec<(String, String, String)> {
        let mut stmt = store
            .conn()
            .prepare(
                "SELECT name, type, COALESCE(sql, '') FROM sqlite_schema \
                 WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    }

    #[test]
    fn numbers_are_contiguous_from_one() {
        for (index, (number, _)) in MIGRATIONS.iter().enumerate() {
            assert_eq!(*number as usize, index + 1, "migration numbers must be 1, 2, 3…");
        }
    }

    #[test]
    fn fresh_database_reaches_the_last_version() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.version().unwrap(), MIGRATIONS.last().unwrap().0);
    }

    #[test]
    fn step_by_step_equals_from_zero() {
        let dir = std::env::temp_dir().join(format!("bl-store-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stepwise.db");
        let _ = std::fs::remove_file(&path);

        // Apply one migration per open, as successive app versions would.
        for (number, sql) in MIGRATIONS {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(sql).unwrap();
            conn.pragma_update(None, "user_version", number).unwrap();
        }
        let stepwise = Store::open(&path).unwrap();
        let fresh = Store::open_in_memory().unwrap();
        assert_eq!(schema(&stepwise), schema(&fresh));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reopening_applies_nothing_twice() {
        let dir = std::env::temp_dir().join(format!("bl-store-reopen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("lib.db");
        let _ = std::fs::remove_file(&path);
        let first = schema(&Store::open(&path).unwrap());
        let second = schema(&Store::open(&path).unwrap());
        assert_eq!(first, second);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuses_a_newer_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 9_999).unwrap();
        assert!(matches!(
            Store::init(conn),
            Err(StoreError::TooNew { found: 9_999, .. })
        ));
    }

    #[test]
    fn deleting_a_book_drops_its_progress() {
        let store = Store::open_in_memory().unwrap();
        let c = store.conn();
        c.execute(
            "INSERT INTO books (id, title, file_path, added_at, spine_count) VALUES ('b', 'T', '/x.epub', 1, 3)",
            [],
        )
        .unwrap();
        c.execute(
            "INSERT INTO progress (book_id, chapter_index, updated_at) VALUES ('b', 2, 1)",
            [],
        )
        .unwrap();
        c.execute("DELETE FROM books WHERE id = 'b'", []).unwrap();
        let left: i64 = c
            .query_row("SELECT COUNT(*) FROM progress", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }
}
