//! Checks used when moving a library file between locations (for example the Mac beta's
//! library into the sandboxed app, R-14): inspect a library without changing or creating it,
//! fold a copied WAL into a self-contained file, and normalize a closed library to a single
//! file so it can be moved with one rename.

use std::collections::BTreeMap;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Serialize;

use kafkade_store::{Progress, StoreError};

use crate::DbError;
use crate::database::{LIBRARY_MIGRATIONS, LIBRARY_STEPS, LIBRARY_TABLES};
use crate::legacy::{LegacyHistory, legacy_history};

/// Tables whose row counts must survive a move unchanged: entities and their relationships.
pub const LIBRARY_COUNT_TABLES: &[&str] = &[
    "books",
    "authors",
    "book_authors",
    "isbns",
    "reading_sessions",
    "reading_progress",
    "tags",
    "book_tags",
    "shelves",
    "book_shelves",
    "notes",
    "reviews",
    "import_logs",
];

/// Oldest schema version whose upgrade to the current version keeps every
/// [`LIBRARY_COUNT_TABLES`] row: V8 and V9 rewrite tags and shelves.
pub const MIN_MOVABLE_SCHEMA_VERSION: i64 = 10;

/// What a library file contains, read without changing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LibraryInspection {
    /// The file is marked as a toku library (or carries an earlier build's history) and has a
    /// `books` table.
    pub is_toku_library: bool,
    /// Last migration step applied, if the file belongs to the library's migration set.
    pub schema_version: Option<i64>,
    /// Highest migration this build knows.
    pub current_schema_version: i64,
    /// `PRAGMA integrity_check` rows other than `ok`; empty when the file is intact.
    pub integrity_problems: Vec<String>,
    /// Number of `PRAGMA foreign_key_check` violations.
    pub foreign_key_violations: i64,
    /// Row counts for the [`LIBRARY_COUNT_TABLES`] present in the file.
    pub counts: BTreeMap<String, i64>,
}

impl LibraryInspection {
    /// Whether any library table has rows (an empty library has none).
    pub fn has_user_data(&self) -> bool {
        self.counts.values().any(|&n| n > 0)
    }
}

/// Highest migration step this build knows.
pub fn current_schema_version() -> i64 {
    LIBRARY_STEPS.last().map_or(0, |m| i64::from(m.step))
}

fn open_flags(read_only: bool) -> OpenFlags {
    let access = if read_only {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } else {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    };
    // No SQLITE_OPEN_CREATE: a missing file is an error, never a new empty library.
    access | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX
}

fn missing(path: &Path) -> DbError {
    DbError::NotFound(format!("no library file at {}", path.display()))
}

/// Inspect the library at `path` read-only, without migrations. Fails if the file is missing.
///
/// A read-only open of a WAL-mode file can create empty `-wal`/`-shm` files next to it, so use
/// this on files the caller owns (a private copy, or the app's own library).
pub fn inspect_library(path: &Path) -> Result<LibraryInspection, DbError> {
    if !path.is_file() {
        return Err(missing(path));
    }
    let conn = Connection::open_with_flags(path, open_flags(true))?;
    inspect_connection(&conn)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, DbError> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Whether the file is a toku library, and the step it has reached: from the runner's marks,
/// or, for a library an earlier build made, from its `refinery` history (temporary, kafkade-core
/// D3). Read in one snapshot, so another opener carrying it over can't fall between the reads.
fn read_step(conn: &Connection) -> Result<(bool, Option<i64>), DbError> {
    let snapshot = conn.unchecked_transaction()?;
    let marked = |step: u32| -> Result<(bool, Option<i64>), DbError> {
        Ok((table_exists(&snapshot, "books")?, Some(i64::from(step))))
    };
    let result = match LIBRARY_MIGRATIONS.progress(&snapshot) {
        Ok(Progress::At { step, .. }) => marked(step)?,
        Err(StoreError::Ahead { found, .. }) => marked(found)?,
        Err(StoreError::UnmarkedNotEmpty) => {
            match legacy_history(&snapshot, LIBRARY_STEPS, LIBRARY_TABLES)? {
                Some(LegacyHistory::InRange(step) | LegacyHistory::Ahead(step)) => {
                    (true, Some(i64::from(step)))
                }
                None => (false, None),
            }
        }
        Ok(Progress::Empty) | Err(StoreError::AnotherSet | StoreError::UnmarkedNumbered { .. }) => {
            (false, None)
        }
        Err(e) => return Err(e.into()),
    };
    snapshot.finish()?;
    Ok(result)
}

fn inspect_connection(conn: &Connection) -> Result<LibraryInspection, DbError> {
    let (is_toku_library, schema_version) = read_step(conn)?;

    let mut integrity_problems = Vec::new();
    {
        let mut stmt = conn.prepare("PRAGMA integrity_check")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let row = row?;
            if row != "ok" {
                integrity_problems.push(row);
            }
        }
    }

    let foreign_key_violations = {
        let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
        let mut rows = stmt.query([])?;
        let mut n = 0i64;
        while rows.next()?.is_some() {
            n += 1;
        }
        n
    };

    let mut counts = BTreeMap::new();
    for &table in LIBRARY_COUNT_TABLES {
        if table_exists(conn, table)? {
            let n: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM \"{table}\""), [], |r| {
                r.get(0)
            })?;
            counts.insert(table.to_string(), n);
        }
    }

    Ok(LibraryInspection {
        is_toku_library,
        schema_version,
        current_schema_version: current_schema_version(),
        integrity_problems,
        foreign_key_violations,
        counts,
    })
}

/// Write a consistent, self-contained copy of the library at `src` to `dst` (`VACUUM INTO`).
///
/// `src` is opened read-write without create, so a `-wal` copied next to it is replayed first;
/// pass a private copy, never a file another app owns. `dst` must not exist.
pub fn compact_copy(src: &Path, dst: &Path) -> Result<(), DbError> {
    if !src.is_file() {
        return Err(missing(src));
    }
    if dst.exists() {
        return Err(DbError::InvalidOperation(format!(
            "{} already exists",
            dst.display()
        )));
    }
    let dst_str = dst
        .to_str()
        .ok_or_else(|| DbError::Io(format!("path is not UTF-8: {}", dst.display())))?;
    let conn = Connection::open_with_flags(src, open_flags(false))?;
    conn.execute("VACUUM INTO ?1", [dst_str])?;
    Ok(())
}

/// Fold the WAL of a closed library into its main file and switch it to rollback-journal mode,
/// so `path` alone holds the whole library and can be moved with one rename. SQLite removes the
/// `-wal` and `-shm` files when this connection closes. Fails if the file is missing or another
/// connection keeps the WAL busy.
pub fn normalize_to_single_file(path: &Path) -> Result<(), DbError> {
    if !path.is_file() {
        return Err(missing(path));
    }
    let conn = Connection::open_with_flags(path, open_flags(false))?;
    let (busy, _log, _checkpointed): (i64, i64, i64) =
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?;
    if busy != 0 {
        return Err(DbError::InvalidOperation(
            "the library is in use; close it and try again".to_string(),
        ));
    }
    let mode: String = conn.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(DbError::InvalidOperation(format!(
            "could not switch the library to a single file (journal mode {mode})"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BookRepository, Database};
    use std::fs;
    use toku_core::Book;

    fn add_books(db: &Database, n: usize) {
        let repo = BookRepository::new(db);
        for i in 0..n {
            repo.create_book(&Book::new(format!("Book {i}"))).unwrap();
        }
    }

    #[test]
    fn inspect_never_creates_a_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        assert!(matches!(inspect_library(&path), Err(DbError::NotFound(_))));
        assert!(!path.exists());
        assert!(compact_copy(&path, &dir.path().join("out.db")).is_err());
        assert!(normalize_to_single_file(&path).is_err());
        assert!(matches!(
            Database::open_existing(&path),
            Err(DbError::NotFound(_))
        ));
        assert!(!path.exists());
    }

    #[test]
    fn inspect_reports_schema_integrity_and_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let db = Database::open(&path).unwrap();
            add_books(&db, 3);
        }
        let report = inspect_library(&path).unwrap();
        assert!(report.is_toku_library);
        assert_eq!(report.schema_version, Some(current_schema_version()));
        assert!(report.integrity_problems.is_empty());
        assert_eq!(report.foreign_key_violations, 0);
        assert_eq!(report.counts["books"], 3);
        assert!(report.has_user_data());
    }

    #[test]
    fn a_fresh_library_has_no_user_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        drop(Database::open(&path).unwrap());
        assert!(!inspect_library(&path).unwrap().has_user_data());
    }

    #[test]
    fn a_foreign_sqlite_file_is_not_a_toku_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE notes_app (x TEXT); INSERT INTO notes_app VALUES ('a');")
            .unwrap();
        let report = inspect_library(&path).unwrap();
        assert!(!report.is_toku_library);
        assert_eq!(report.schema_version, None);
        assert!(report.counts.is_empty());
    }

    #[test]
    fn a_corrupt_file_fails_to_inspect() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        fs::write(&path, vec![0x42u8; 8192]).unwrap();
        assert!(inspect_library(&path).is_err());
    }

    /// A copied db + WAL (taken while the writer still had the WAL open) yields every committed
    /// row once compacted, and the copy is a single self-contained file.
    #[test]
    fn compact_copy_includes_rows_that_only_exist_in_the_wal() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("src");
        let staging = dir.path().join("staging");
        fs::create_dir_all(&staging).unwrap();
        let src = src_dir.join("library.db");
        let writer = Database::open(&src).unwrap();
        writer
            .conn
            .pragma_update(None, "wal_autocheckpoint", 0)
            .unwrap();
        add_books(&writer, 4);
        let wal = src_dir.join("library.db-wal");
        assert!(
            fs::metadata(&wal).unwrap().len() > 0,
            "rows should sit in the WAL"
        );

        // Copy the main file and WAL only (the -shm index is rebuilt from the WAL).
        fs::copy(&src, staging.join("library.db")).unwrap();
        fs::copy(&wal, staging.join("library.db-wal")).unwrap();
        drop(writer);

        let out = dir.path().join("compact.db");
        compact_copy(&staging.join("library.db"), &out).unwrap();
        let report = inspect_library(&out).unwrap();
        assert_eq!(report.counts["books"], 4);
        assert!(report.integrity_problems.is_empty());
        assert!(!dir.path().join("compact.db-wal").exists());
    }

    #[test]
    fn compact_copy_refuses_an_existing_destination() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("library.db");
        drop(Database::open(&src).unwrap());
        let out = dir.path().join("out.db");
        fs::write(&out, b"keep me").unwrap();
        assert!(compact_copy(&src, &out).is_err());
        assert_eq!(fs::read(&out).unwrap(), b"keep me");
    }

    #[test]
    fn normalize_leaves_a_single_file_with_all_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let db = Database::open(&path).unwrap();
            db.conn
                .pragma_update(None, "wal_autocheckpoint", 0)
                .unwrap();
            add_books(&db, 2);
        }
        normalize_to_single_file(&path).unwrap();
        assert!(!dir.path().join("library.db-wal").exists());
        assert!(!dir.path().join("library.db-shm").exists());
        let moved = dir.path().join("moved.db");
        fs::rename(&path, &moved).unwrap();
        assert_eq!(inspect_library(&moved).unwrap().counts["books"], 2);
    }

    /// A library from the oldest movable schema keeps every counted row through the upgrade.
    #[test]
    fn upgrading_from_the_oldest_movable_schema_keeps_counts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "foreign_keys", "ON").unwrap();
            LIBRARY_MIGRATIONS
                .migrate_to(&mut conn, MIN_MOVABLE_SCHEMA_VERSION as u32)
                .unwrap();
            conn.execute_batch(
                "INSERT INTO books (id, title, status, created_at, updated_at)
                     VALUES ('b1', 'Old', 'want-to-read', '2024-01-01', '2024-01-01');
                 INSERT INTO tags (id, name, tag_type, created_at)
                     VALUES ('t1', 'fiction', 'general', '2024-01-01');
                 INSERT INTO book_tags (book_id, tag_id) VALUES ('b1', 't1');",
            )
            .unwrap();
        }
        let before = inspect_library(&path).unwrap();
        assert_eq!(before.schema_version, Some(MIN_MOVABLE_SCHEMA_VERSION));
        drop(Database::open_existing(&path).unwrap());
        let after = inspect_library(&path).unwrap();
        assert_eq!(after.schema_version, Some(current_schema_version()));
        for (table, n) in &before.counts {
            assert_eq!(after.counts[table], *n, "{table}");
        }
        assert_eq!(after.counts["book_tags"], 1);
    }

    fn fixture_copy(path_in_repo: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(path_in_repo);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        fs::copy(src, &path).unwrap();
        (dir, path)
    }

    /// Inspects `path` and checks the main file's bytes didn't change.
    fn inspect_unchanged(path: &Path) -> LibraryInspection {
        let before = fs::read(path).unwrap();
        let report = inspect_library(path).unwrap();
        assert_eq!(
            fs::read(path).unwrap(),
            before,
            "inspection changed the file"
        );
        report
    }

    #[test]
    fn a_library_made_by_refinery_reads_its_history_until_carried_over() {
        let (_dir, path) = fixture_copy("tests/fixtures/refinery-v10.db");
        let before = inspect_unchanged(&path);
        assert!(before.is_toku_library);
        assert_eq!(before.schema_version, Some(10));
        assert_eq!(before.current_schema_version, 27);

        drop(Database::open_existing(&path).unwrap());
        let after = inspect_unchanged(&path);
        assert!(after.is_toku_library);
        assert_eq!(after.schema_version, Some(27));
        for (table, n) in &before.counts {
            assert_eq!(after.counts[table], *n, "{table}");
        }
    }

    #[test]
    fn a_library_from_a_newer_build_reports_its_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        drop(Database::open(&path).unwrap());
        normalize_to_single_file(&path).unwrap();
        {
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", 28).unwrap();
        }
        let report = inspect_unchanged(&path);
        assert!(report.is_toku_library);
        assert_eq!(report.schema_version, Some(28));
    }

    #[test]
    fn the_relays_files_are_not_toku_libraries() {
        // A relay database made by an earlier build, at step 10.
        let (_dir, path) = fixture_copy("../toku-sync/tests/fixtures/refinery-v10.db");
        let report = inspect_unchanged(&path);
        assert!(!report.is_toku_library);
        assert_eq!(report.schema_version, None);

        // At step 1, where both sets' step is called `initial_schema`.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("relay.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(include_str!(
                "../../toku-sync/migrations/V1__initial_schema.sql"
            ))
            .unwrap();
            conn.execute_batch(
                "CREATE TABLE refinery_schema_history(
                     version int4 PRIMARY KEY, name VARCHAR(255),
                     applied_on VARCHAR(255), checksum VARCHAR(255));
                 INSERT INTO refinery_schema_history VALUES (1, 'initial_schema', '', '0');",
            )
            .unwrap();
        }
        let report = inspect_unchanged(&path);
        assert!(!report.is_toku_library);
        assert_eq!(report.schema_version, None);

        // Marked for the relay's set.
        static RELAY_STEPS: &[kafkade_store::Migration] = &[kafkade_store::Migration {
            step: 1,
            name: "initial_schema",
            sql: include_str!("../../toku-sync/migrations/V1__initial_schema.sql"),
        }];
        static RELAY: kafkade_store::MigrationSet =
            kafkade_store::MigrationSet::new("toku-sync-server", RELAY_STEPS);
        let path = dir.path().join("marked-relay.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            RELAY.migrate(&mut conn).unwrap();
        }
        let report = inspect_unchanged(&path);
        assert!(!report.is_toku_library);
        assert_eq!(report.schema_version, None);
    }

    #[test]
    fn an_unmarked_file_with_tables_and_no_history_is_not_a_toku_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("other.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("CREATE TABLE books (id TEXT PRIMARY KEY)")
                .unwrap();
        }
        let report = inspect_unchanged(&path);
        assert!(!report.is_toku_library);
        assert_eq!(report.schema_version, None);
    }
}
