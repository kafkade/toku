use std::path::{Path, PathBuf};

use std::time::Duration;

use kafkade_store::{Migration, MigrationSet, StoreError};
use rusqlite::Connection;

use crate::DbError;
use crate::legacy::{HISTORY_TABLE, LegacyHistory, legacy_history};

#[cfg(feature = "sqlcipher")]
use toku_core::SyncKey;

const fn step(step: u32, name: &'static str, sql: &'static str) -> Migration {
    Migration { step, name, sql }
}

/// Every released library migration, in order, numbered as `refinery` numbered them. A released
/// step never changes (its fingerprint is checked in `tests/migration_runner.rs`); add a new one.
pub(crate) static LIBRARY_STEPS: &[Migration] = &[
    step(
        1,
        "initial_schema",
        include_str!("../migrations/V1__initial_schema.sql"),
    ),
    step(
        2,
        "import_support",
        include_str!("../migrations/V2__import_support.sql"),
    ),
    step(
        3,
        "reading_sessions",
        include_str!("../migrations/V3__reading_sessions.sql"),
    ),
    step(
        4,
        "shelves_tags",
        include_str!("../migrations/V4__shelves_tags.sql"),
    ),
    step(
        5,
        "fts5_authors",
        include_str!("../migrations/V5__fts5_authors.sql"),
    ),
    step(
        6,
        "reading_progress",
        include_str!("../migrations/V6__reading_progress.sql"),
    ),
    step(
        7,
        "calibre_import",
        include_str!("../migrations/V7__calibre_import.sql"),
    ),
    step(
        8,
        "migrate_shelves_to_tags",
        include_str!("../migrations/V8__migrate_shelves_to_tags.sql"),
    ),
    step(
        9,
        "tag_types",
        include_str!("../migrations/V9__tag_types.sql"),
    ),
    step(10, "works", include_str!("../migrations/V10__works.sql")),
    step(
        11,
        "smart_shelves",
        include_str!("../migrations/V11__smart_shelves.sql"),
    ),
    step(12, "sync", include_str!("../migrations/V12__sync.sql")),
    step(
        13,
        "sync_conflicts",
        include_str!("../migrations/V13__sync_conflicts.sql"),
    ),
    step(
        14,
        "soft_delete_device",
        include_str!("../migrations/V14__soft_delete_device.sql"),
    ),
    step(
        15,
        "notes_reviews_settings",
        include_str!("../migrations/V15__notes_reviews_settings.sql"),
    ),
    step(
        16,
        "web_auth",
        include_str!("../migrations/V16__web_auth.sql"),
    ),
    step(17, "files", include_str!("../migrations/V17__files.sql")),
    step(
        18,
        "files_provenance",
        include_str!("../migrations/V18__files_provenance.sql"),
    ),
    step(
        19,
        "sync_device_bootstrap",
        include_str!("../migrations/V19__sync_device_bootstrap.sql"),
    ),
    step(
        20,
        "search_text_authors",
        include_str!("../migrations/V20__search_text_authors.sql"),
    ),
    step(
        21,
        "link_progress_to_sessions",
        include_str!("../migrations/V21__link_progress_to_sessions.sql"),
    ),
    step(22, "covers", include_str!("../migrations/V22__covers.sql")),
    step(
        23,
        "order_independent_merge",
        include_str!("../migrations/V23__order_independent_merge.sql"),
    ),
    step(
        24,
        "relationship_sync",
        include_str!("../migrations/V24__relationship_sync.sql"),
    ),
    step(
        25,
        "books_added_index",
        include_str!("../migrations/V25__books_added_index.sql"),
    ),
    step(
        26,
        "lossless_goodreads",
        include_str!("../migrations/V26__lossless_goodreads.sql"),
    ),
    step(
        27,
        "sync_enrollment",
        include_str!("../migrations/V27__sync_enrollment.sql"),
    ),
];

/// The library's migration set (`toku-library`), run by kafkade-core's migration runner. The
/// name is fixed forever: renaming it would make every existing library another set's file.
pub static LIBRARY_MIGRATIONS: MigrationSet = MigrationSet::new(LIBRARY_SET, LIBRARY_STEPS);

const LIBRARY_SET: &str = "toku-library";

/// Brings an opened (and, if encrypted, unlocked) library up to date. Refuses, without writing
/// anything, a file the runner refuses; turns on WAL only after the migrations succeed, so no
/// refusal follows a write (specs/003-licence-migration-runner, data model).
///
/// Waits up to [`OPEN_LOCK_WAIT`] for another opener's lock throughout (unless the connection
/// already has a wait), then gives the connection its own setting back.
fn migrate(conn: &mut Connection, wal: bool) -> Result<(), DbError> {
    let previous_wait: i64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
    if previous_wait == 0 {
        conn.busy_timeout(OPEN_LOCK_WAIT)?;
    }
    let result = migrate_and_set_wal(conn, wal);
    if previous_wait == 0 {
        conn.busy_timeout(Duration::ZERO)?;
    }
    result
}

fn migrate_and_set_wal(conn: &mut Connection, wal: bool) -> Result<(), DbError> {
    match LIBRARY_MIGRATIONS.progress(conn) {
        Err(StoreError::UnmarkedNotEmpty) => carry_over(conn)?,
        other => {
            other?;
        }
    }
    LIBRARY_MIGRATIONS.migrate(conn)?;
    if wal {
        conn.pragma_update(None, "journal_mode", "WAL")?;
    }
    Ok(())
}

/// The tables a library has from its first step (see `legacy_history`).
pub(crate) const LIBRARY_TABLES: &[&str] = &["books"];

/// How long an open waits for another opener's lock while it checks, carries over and migrates
/// the library (the runner's own default).
const OPEN_LOCK_WAIT: Duration = Duration::from_secs(5);

/// Temporary (kafkade-core D3): remove once no library from before the runner can exist.
///
/// Carries over a library an earlier build made with `refinery`: records the step its history
/// reached and drops the history, in one transaction, so the runner takes over from there. Any
/// other unmarked file is refused before anything is written or locked.
fn carry_over(conn: &mut Connection) -> Result<(), DbError> {
    // One read snapshot, so another opener's carry-over can't land between the check's reads.
    let snapshot = conn.unchecked_transaction()?;
    let found = legacy_history(&snapshot, LIBRARY_STEPS, LIBRARY_TABLES)?;
    snapshot.finish()?;
    match found {
        Some(LegacyHistory::InRange(_)) => {}
        Some(LegacyHistory::Ahead(step)) => {
            return Err(DbError::LegacyHistory {
                set: LIBRARY_SET,
                found: Some(step),
            });
        }
        None => {
            // Another opener may have carried it over since `progress` was read.
            if LIBRARY_MIGRATIONS.progress(conn).is_ok() {
                return Ok(());
            }
            return Err(DbError::LegacyHistory {
                set: LIBRARY_SET,
                found: None,
            });
        }
    }
    carry_over_in_transaction(conn)
}

/// The carry-over's transaction: takes the write lock, reads the state again, adopts and drops
/// the history, and commits; rolls back on any error.
fn carry_over_in_transaction(conn: &mut Connection) -> Result<(), DbError> {
    conn.execute_batch("BEGIN IMMEDIATE")?;
    let result = adopt_legacy_library(conn);
    match result {
        Ok(()) => conn.execute_batch("COMMIT")?,
        Err(_) => {
            // The transaction may already be gone if SQLite rolled it back itself.
            if !conn.is_autocommit() {
                conn.execute_batch("ROLLBACK")?;
            }
        }
    }
    result
}

fn adopt_legacy_library(conn: &mut Connection) -> Result<(), DbError> {
    // Read again under the write lock: another opener may have carried it over first.
    match LIBRARY_MIGRATIONS.progress(conn) {
        Err(StoreError::UnmarkedNotEmpty) => {}
        other => {
            other?;
            return Ok(());
        }
    }
    let step = match legacy_history(conn, LIBRARY_STEPS, LIBRARY_TABLES)? {
        Some(LegacyHistory::InRange(step)) => step,
        found => {
            return Err(DbError::LegacyHistory {
                set: LIBRARY_SET,
                found: match found {
                    Some(LegacyHistory::Ahead(step)) => Some(step),
                    _ => None,
                },
            });
        }
    };
    LIBRARY_MIGRATIONS.adopt(conn, step)?;
    conn.execute_batch(&format!("DROP TABLE {HISTORY_TABLE}"))?;
    #[cfg(test)]
    if tests::FAIL_AFTER_DROP.with(std::cell::Cell::get) {
        return Err(DbError::InvalidOperation(
            "test fault after the drop".to_string(),
        ));
    }
    Ok(())
}

/// Wraps a SQLite connection with schema migrations and configuration.
pub struct Database {
    pub conn: Connection,
}

/// Process-global at-rest DB unlock key (ADR-016 D4/D5).
///
/// When the `sqlcipher` feature is on and the local database is encrypted, the
/// entry point (CLI / web server) resolves the key **once** and installs it here
/// for the process lifetime. The `*_default` constructors then transparently
/// open the database keyed, so the many request-time open sites need no
/// key-threading. The base `open`/`open_no_migrate`/`open_encrypted`
/// constructors never consult this global — migration and tests depend on their
/// exact, unambiguous behavior.
#[cfg(feature = "sqlcipher")]
mod key_state {
    use std::sync::OnceLock;

    use toku_core::SyncKey;

    static DB_KEY: OnceLock<SyncKey> = OnceLock::new();

    /// Install the process unlock key. Returns `Err` if one is already set.
    pub fn set_process_db_key(key: SyncKey) -> Result<(), &'static str> {
        DB_KEY.set(key).map_err(|_| "process DB key already set")
    }

    /// The installed process unlock key, if any.
    pub fn process_db_key() -> Option<&'static SyncKey> {
        DB_KEY.get()
    }
}

#[cfg(feature = "sqlcipher")]
pub use key_state::{process_db_key, set_process_db_key};

/// Apply a raw 256-bit key to a freshly opened SQLCipher connection and confirm
/// it decrypts the header.
///
/// The key is passed as a raw hex blob (`PRAGMA key = "x'<64hex>'"`) so
/// SQLCipher uses it directly and does **not** run its own weaker PBKDF2 — Toku
/// derives the key with Argon2id (`SyncKey::derive`) itself. This must be the
/// **first** statement after `Connection::open`, before WAL / foreign_keys /
/// migrations, because SQLCipher needs the key before the header is read.
///
/// A wrong key surfaces as a clean [`DbError::Encryption`] on the probe query
/// (SQLCipher returns `SQLITE_NOTADB`) — never a panic, never a partial open.
#[cfg(feature = "sqlcipher")]
fn apply_key(conn: &Connection, key: &SyncKey) -> Result<(), DbError> {
    use rusqlite::OptionalExtension as _;
    use std::fmt::Write as _;

    // Refuse to continue unless SQLCipher is the SQLite actually in use. If a
    // system libsqlite3 is linked ahead of the bundled SQLCipher (e.g. an app
    // passing `-lsqlite3`), `PRAGMA key` is silently ignored and the database
    // would be written in plaintext. Plain SQLite returns no row here.
    let cipher_version: Option<String> = conn
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .optional()
        .map_err(|e| DbError::Encryption(format!("failed to query SQLCipher version: {e}")))?;
    if cipher_version.is_none_or(|v| v.is_empty()) {
        return Err(DbError::Encryption(
            "SQLCipher is not active (another SQLite library was linked); refusing to open \
             without encryption"
                .to_string(),
        ));
    }

    let mut hex = String::with_capacity(64);
    for byte in key.as_exported_bytes() {
        write!(hex, "{byte:02x}").expect("writing to String cannot fail");
    }
    // `PRAGMA key` does not accept bound parameters; the value is our own hex of
    // a fixed-length key, so there is no untrusted interpolation here.
    conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
        .map_err(|e| DbError::Encryption(format!("failed to apply key: {e}")))?;

    // Force the header to be read/decrypted. A wrong key fails here.
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(|_| {
            DbError::Encryption(
                "incorrect passphrase or not an encrypted Toku database".to_string(),
            )
        })?;
    Ok(())
}

impl Database {
    /// Open (or create) the database at the given path and run migrations.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| DbError::Io(e.to_string()))?;
        }

        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        migrate(&mut conn, true)?;

        Ok(Self { conn })
    }

    /// Open an **existing** database and run migrations; never creates a file.
    ///
    /// Use this wherever a library is expected to exist, so a missing file is reported
    /// instead of silently replaced by an empty library.
    pub fn open_existing(path: &Path) -> Result<Self, DbError> {
        if !path.is_file() {
            return Err(DbError::NotFound(format!(
                "no library file at {}",
                path.display()
            )));
        }
        let mut conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_URI
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        migrate(&mut conn, true)?;

        Ok(Self { conn })
    }

    /// Open the database without running migrations.
    ///
    /// Use this for request-time reads after migrations have already run
    /// at startup via [`Database::open`].
    pub fn open_no_migrate(path: &Path) -> Result<Self, DbError> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self { conn })
    }

    /// Open an in-memory database (for testing).
    pub fn open_in_memory() -> Result<Self, DbError> {
        let mut conn = Connection::open_in_memory()?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        migrate(&mut conn, false)?;

        Ok(Self { conn })
    }

    /// Open (or create) an **encrypted** database and run migrations.
    ///
    /// Mirrors [`Database::open`] but applies `key` via SQLCipher's `PRAGMA key`
    /// as the first statement, before foreign_keys, migrations and WAL. A wrong
    /// key yields [`DbError::Encryption`] rather than a panic or partial open.
    ///
    /// Only available when the `sqlcipher` feature is enabled.
    #[cfg(feature = "sqlcipher")]
    pub fn open_encrypted(path: &Path, key: &SyncKey) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| DbError::Io(e.to_string()))?;
        }

        let mut conn = Connection::open(path)?;
        apply_key(&conn, key)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        migrate(&mut conn, true)?;

        Ok(Self { conn })
    }

    /// Open an **encrypted** database without running migrations.
    ///
    /// Mirrors [`Database::open_no_migrate`] but applies `key` first. Use for
    /// request-time reads after migrations have already run at startup via
    /// [`Database::open_encrypted`].
    ///
    /// Only available when the `sqlcipher` feature is enabled.
    #[cfg(feature = "sqlcipher")]
    pub fn open_no_migrate_encrypted(path: &Path, key: &SyncKey) -> Result<Self, DbError> {
        let conn = Connection::open(path)?;
        apply_key(&conn, key)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        Ok(Self { conn })
    }

    /// Open (or create) the database and run migrations, transparently keyed
    /// when a process unlock key is installed (see [`set_process_db_key`]).
    ///
    /// This is the constructor application entry points should use. With the
    /// `sqlcipher` feature **off**, it is identical to [`Database::open`].
    pub fn open_default(path: &Path) -> Result<Self, DbError> {
        #[cfg(feature = "sqlcipher")]
        if let Some(key) = key_state::process_db_key() {
            return Self::open_encrypted(path, key);
        }
        Self::open(path)
    }

    /// Open the database without migrations, transparently keyed when a process
    /// unlock key is installed. With `sqlcipher` off, identical to
    /// [`Database::open_no_migrate`].
    pub fn open_no_migrate_default(path: &Path) -> Result<Self, DbError> {
        #[cfg(feature = "sqlcipher")]
        if let Some(key) = key_state::process_db_key() {
            return Self::open_no_migrate_encrypted(path, key);
        }
        Self::open_no_migrate(path)
    }

    /// Returns the default data directory for the current platform.
    pub fn default_data_dir() -> Result<PathBuf, DbError> {
        if let Ok(dir) = std::env::var("TOKU_DATA_DIR") {
            return Ok(PathBuf::from(dir));
        }

        let proj_dirs = directories::ProjectDirs::from("com", "kafkade", "toku")
            .ok_or_else(|| DbError::Io("could not determine data directory".to_string()))?;

        Ok(proj_dirs.data_dir().to_path_buf())
    }

    /// Returns the default database file path.
    pub fn default_db_path() -> Result<PathBuf, DbError> {
        Ok(Self::default_data_dir()?.join("toku.db"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_in_memory_runs_migrations() {
        let db = Database::open_in_memory().unwrap();
        // Verify the books table exists
        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM books", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn open_file_creates_and_migrates() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db_path = tmp.path().join("test.db");
        let db = Database::open(&db_path).unwrap();

        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM books", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[cfg(feature = "sqlcipher")]
    mod encrypted {
        use super::*;
        use toku_core::SyncKey;

        fn test_key(pass: &str) -> SyncKey {
            let salt: [u8; 16] = [9; 16];
            SyncKey::derive(pass, &salt).unwrap()
        }

        #[test]
        fn open_encrypted_roundtrip() {
            let tmp = tempfile::TempDir::new().unwrap();
            let db_path = tmp.path().join("enc.db");
            let key = test_key("correct horse");

            {
                let db = Database::open_encrypted(&db_path, &key).unwrap();
                db.conn
                    .execute(
                        "INSERT INTO books (id, title, created_at, updated_at) \
                         VALUES (?1, ?2, ?3, ?3)",
                        (
                            "01972123-abcd-7000-8000-000000000001",
                            "Dune",
                            "2026-07-27T00:00:00Z",
                        ),
                    )
                    .unwrap();
            }

            // Reopen without migrating, same key, data survives.
            let db = Database::open_no_migrate_encrypted(&db_path, &key).unwrap();
            let title: String = db
                .conn
                .query_row("SELECT title FROM books LIMIT 1", [], |r| r.get(0))
                .unwrap();
            assert_eq!(title, "Dune");
        }

        #[test]
        fn wrong_key_fails_cleanly() {
            let tmp = tempfile::TempDir::new().unwrap();
            let db_path = tmp.path().join("enc.db");
            let key = test_key("correct horse");
            let wrong = test_key("battery staple");

            {
                let _db = Database::open_encrypted(&db_path, &key).unwrap();
            }

            let err = Database::open_no_migrate_encrypted(&db_path, &wrong);
            match err {
                Err(DbError::Encryption(msg)) => {
                    assert!(msg.contains("incorrect passphrase"), "got: {msg}");
                }
                Err(other) => panic!("expected Encryption error, got {other:?}"),
                Ok(_) => panic!("expected wrong key to fail"),
            }
        }

        #[test]
        fn plaintext_db_opened_with_key_fails_cleanly() {
            let tmp = tempfile::TempDir::new().unwrap();
            let db_path = tmp.path().join("plain.db");
            let key = test_key("correct horse");

            // Create a plaintext DB.
            {
                let _db = Database::open(&db_path).unwrap();
            }

            let err = Database::open_no_migrate_encrypted(&db_path, &key);
            match err {
                Err(DbError::Encryption(_)) => {}
                Err(other) => panic!("expected Encryption error, got {other:?}"),
                Ok(_) => panic!("expected plaintext-with-key to fail"),
            }
        }
    }

    thread_local! {
        /// Makes the carry-over fail after dropping the history, before committing.
        pub(super) static FAIL_AFTER_DROP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn legacy_copy() -> (tempfile::TempDir, PathBuf) {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/refinery-v10.db");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        std::fs::copy(src, &path).unwrap();
        (dir, path)
    }

    fn history_rows(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM refinery_schema_history", [], |r| {
            r.get(0)
        })
        .unwrap()
    }

    /// An opener that read the library as unmarked, then lost the race to another opener,
    /// finds it marked once it holds the lock, and goes on without carrying it over again.
    #[test]
    fn a_carry_over_that_loses_the_race_succeeds() {
        let (_dir, path) = legacy_copy();
        let mut late = Connection::open(&path).unwrap();
        assert!(matches!(
            LIBRARY_MIGRATIONS.progress(&late),
            Err(StoreError::UnmarkedNotEmpty)
        ));

        drop(Database::open_existing(&path).unwrap());

        carry_over_in_transaction(&mut late).unwrap();
        carry_over(&mut late).unwrap();
        assert!(matches!(
            LIBRARY_MIGRATIONS.progress(&late),
            Ok(kafkade_store::Progress::At { step: 27, .. })
        ));
    }

    /// A failure after the history is dropped rolls back the drop and the marks together.
    #[test]
    fn a_failed_carry_over_leaves_the_library_as_it_was() {
        let (_dir, path) = legacy_copy();
        FAIL_AFTER_DROP.with(|f| f.set(true));
        let result = Database::open_existing(&path);
        FAIL_AFTER_DROP.with(|f| f.set(false));
        assert!(result.is_err());

        let conn = Connection::open(&path).unwrap();
        let header: (i32, i32) = (
            conn.query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap(),
            conn.query_row("PRAGMA application_id", [], |r| r.get(0))
                .unwrap(),
        );
        assert_eq!(header, (0, 0));
        assert_eq!(history_rows(&conn), 10);
    }
}
