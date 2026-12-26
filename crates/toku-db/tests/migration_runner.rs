//! The library's migration set on kafkade-core's runner (specs/003-licence-migration-runner):
//! released steps keep their fingerprints, a library made by an earlier build (`refinery`) is
//! carried over once, and anything that isn't this set's file is refused without being written.

use std::path::{Path, PathBuf};

use kafkade_store::{Migration, MigrationSet, Progress};
use rusqlite::Connection;
use tempfile::TempDir;
use toku_db::{Database, LIBRARY_MIGRATIONS};

/// The fingerprint of every released step. A released step never changes: add a new step
/// instead, and its fingerprint here in the same change (kafkade-core D2).
const LIBRARY_FINGERPRINTS: &[(u32, u64)] = &[
    (1, 0x941fa6d8719bf763),
    (2, 0xad244f63afa4b66e),
    (3, 0x1734fef0f307fc7b),
    (4, 0x9092277e11954621),
    (5, 0x7f9b7f2ecbd708d0),
    (6, 0x0eb8e90823c4dc7b),
    (7, 0xa71c0a8476c0c767),
    (8, 0xc2b025855766d84d),
    (9, 0x9435517b8447847a),
    (10, 0x18cced69d49868c8),
    (11, 0x1df4e5a70c763ad7),
    (12, 0xcd3d9a6ba0bc9bef),
    (13, 0xf2e9be4a13b99a6d),
    (14, 0x1aa67a7cfa0e6d70),
    (15, 0x697f8bd1851da174),
    (16, 0x8e530efc4846795a),
    (17, 0x3ae2ab40bf5ea3f4),
    (18, 0x4ae1a19277a635b5),
    (19, 0x469386c8c44b25fc),
    (20, 0x9ea0bd0a9da79a3d),
    (21, 0xbdcd4cec797e8b9d),
    (22, 0xbccab2f2dd0b9190),
    (23, 0x741416314f500990),
    (24, 0x7313553822771e64),
    (25, 0xac89bb3fe48b79de),
    (26, 0xd6beb262fdf08782),
    (27, 0xf3bc5e6cc9c3468d),
];

const RELAY_V1: &str = include_str!("../../toku-sync/migrations/V1__initial_schema.sql");

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn relay_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../toku-sync/tests/fixtures/refinery-v10.db")
}

/// A private copy of a fixture.
fn copy_of(src: &Path) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    std::fs::copy(src, &path).unwrap();
    (dir, path)
}

/// Writes `refinery_schema_history` as refinery 0.10 did.
fn write_history(conn: &Connection, rows: &[(u32, &str)]) {
    conn.execute_batch(
        "CREATE TABLE refinery_schema_history(
             version int4 PRIMARY KEY,
             name VARCHAR(255),
             applied_on VARCHAR(255),
             checksum VARCHAR(255))",
    )
    .unwrap();
    for (version, name) in rows {
        conn.execute(
            "INSERT INTO refinery_schema_history (version, name, applied_on, checksum)
             VALUES (?1, ?2, '2025-01-01T00:00:00Z', '0')",
            (version, name),
        )
        .unwrap();
    }
}

/// A file with the relay's first step and a `refinery` history for it, unmarked.
fn relay_at_step_one(dir: &Path) -> PathBuf {
    let path = dir.join("relay.db");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(RELAY_V1).unwrap();
    write_history(&conn, &[(1, "initial_schema")]);
    path
}

fn sidecars(path: &Path) -> Vec<PathBuf> {
    ["-wal", "-shm", "-journal"]
        .iter()
        .map(|suffix| PathBuf::from(format!("{}{suffix}", path.display())))
        .filter(|p| p.exists())
        .collect()
}

/// Opening `path` is refused, and the file is exactly as it was, with no sidecar files.
fn assert_refused_unchanged(path: &Path) -> String {
    let before = std::fs::read(path).unwrap();
    let err = match Database::open_existing(path) {
        Ok(_) => panic!("expected {} to be refused", path.display()),
        Err(e) => e.to_string(),
    };
    assert_eq!(std::fs::read(path).unwrap(), before, "the file changed");
    assert!(sidecars(path).is_empty(), "sidecars: {:?}", sidecars(path));
    err
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
        .unwrap()
}

fn has_history(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'refinery_schema_history')",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

fn assert_current(conn: &Connection) {
    assert_eq!(
        LIBRARY_MIGRATIONS.progress(conn).unwrap(),
        Progress::At { step: 27, last: 27 }
    );
}

#[test]
fn released_steps_keep_their_fingerprints() {
    let found = LIBRARY_MIGRATIONS.fingerprints();
    for (step, fingerprint) in LIBRARY_FINGERPRINTS {
        let now = found.iter().find(|(s, _)| s == step).map(|(_, f)| *f);
        assert_eq!(now, Some(*fingerprint), "released step {step} changed");
    }
    assert_eq!(
        found.len(),
        LIBRARY_FINGERPRINTS.len(),
        "a new step needs its fingerprint added here"
    );
}

#[test]
fn a_library_made_by_refinery_is_carried_over_once() {
    for name in ["refinery-v27.db", "refinery-v10.db"] {
        let (_dir, path) = copy_of(&fixture(name));
        {
            let db = Database::open_existing(&path).unwrap();
            assert_current(&db.conn);
            assert!(!has_history(&db.conn), "{name}: history kept");
            assert_eq!(count(&db.conn, "books"), 2, "{name}");
            assert_eq!(count(&db.conn, "book_authors"), 1, "{name}");
        }
        // A second open finds it current and changes nothing it holds.
        let db = Database::open_existing(&path).unwrap();
        assert_current(&db.conn);
        assert!(!has_history(&db.conn));
        assert_eq!(count(&db.conn, "books"), 2, "{name}");
    }
}

#[test]
fn a_history_past_the_last_step_is_refused_unchanged() {
    let (_dir, path) = copy_of(&fixture("refinery-v27.db"));
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO refinery_schema_history VALUES (28, 'from_a_newer_build', '', '0')",
            [],
        )
        .unwrap();
    }
    let message = assert_refused_unchanged(&path);
    assert!(message.contains("toku-library"), "{message}");
    assert!(message.contains("28"), "{message}");
    assert!(!message.contains("Made-Up"), "{message}");
}

#[test]
fn an_empty_or_gapped_history_is_refused_unchanged() {
    for delete in [
        "DELETE FROM refinery_schema_history",
        "DELETE FROM refinery_schema_history WHERE version = 5",
    ] {
        let (_dir, path) = copy_of(&fixture("refinery-v10.db"));
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute(delete, []).unwrap();
        }
        assert_refused_unchanged(&path);
    }
}

#[test]
fn the_relays_files_are_refused_unchanged() {
    let (_dir, path) = copy_of(&relay_fixture());
    assert_refused_unchanged(&path);

    // At step 1 both sets' step is called `initial_schema`; the relay's file has no `books`.
    let dir = tempfile::tempdir().unwrap();
    let path = relay_at_step_one(dir.path());
    assert_refused_unchanged(&path);
}

#[test]
fn a_file_marked_for_the_relay_is_refused_unchanged() {
    static RELAY_STEPS: &[Migration] = &[Migration {
        step: 1,
        name: "initial_schema",
        sql: RELAY_V1,
    }];
    static RELAY: MigrationSet = MigrationSet::new("toku-sync-server", RELAY_STEPS);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("relay.db");
    {
        let mut conn = Connection::open(&path).unwrap();
        RELAY.migrate(&mut conn).unwrap();
    }
    assert_refused_unchanged(&path);
}

#[test]
fn an_unmarked_file_without_a_history_is_refused_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("other.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE books (id TEXT PRIMARY KEY)")
            .unwrap();
    }
    assert_refused_unchanged(&path);
}

#[test]
fn an_empty_history_left_on_a_current_library_is_ignored() {
    // An earlier build opening a carried-over library leaves an empty history behind.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    drop(Database::open(&path).unwrap());
    {
        let conn = Connection::open(&path).unwrap();
        write_history(&conn, &[]);
    }
    let db = Database::open_existing(&path).unwrap();
    assert_current(&db.conn);
}

/// Several openers carrying over the same library at once all succeed, and it ends carried
/// over once.
#[test]
fn concurrent_openers_all_succeed() {
    for round in 0..40 {
        let (_dir, path) = copy_of(&fixture("refinery-v10.db"));
        let start = std::sync::Arc::new(std::sync::Barrier::new(4));
        let openers: Vec<_> = (0..4)
            .map(|_| {
                let path = path.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    Database::open_existing(&path).map(drop)
                })
            })
            .collect();
        for opener in openers {
            if let Err(e) = opener.join().unwrap() {
                panic!("round {round}: an opener failed: {e}");
            }
        }
        let db = Database::open_existing(&path).unwrap();
        assert_current(&db.conn);
        assert!(!has_history(&db.conn));
        assert_eq!(count(&db.conn, "books"), 2);
    }
}

#[cfg(feature = "sqlcipher")]
mod encrypted {
    use super::*;
    use toku_core::SyncKey;

    fn test_key() -> SyncKey {
        SyncKey::derive("legacy-pass", &[7; 16]).unwrap()
    }

    fn key_literal(key: &SyncKey) -> String {
        let hex: String = key
            .as_exported_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        format!("PRAGMA key = \"x'{hex}'\";")
    }

    /// An encrypted library as an earlier build left it: steps 1 to 10 and `refinery`'s
    /// history, unmarked.
    fn encrypted_legacy(dir: &Path, key: &SyncKey) -> PathBuf {
        let path = dir.join("library.db");
        let mut conn = Connection::open(&path).unwrap();
        conn.execute_batch(&key_literal(key)).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        LIBRARY_MIGRATIONS.migrate_to(&mut conn, 10).unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 0;
             PRAGMA application_id = 0;
             INSERT INTO books (id, title, status, created_at, updated_at)
                 VALUES ('b1', 'A Made-Up Novel', 'read', '2025-01-01', '2025-01-01');",
        )
        .unwrap();
        let rows: Vec<(u32, &str)> = (1..).zip(STEP_NAMES).collect();
        write_history(&conn, &rows);
        path
    }

    const STEP_NAMES: [&str; 10] = [
        "initial_schema",
        "import_support",
        "reading_sessions",
        "shelves_tags",
        "fts5_authors",
        "reading_progress",
        "calibre_import",
        "migrate_shelves_to_tags",
        "tag_types",
        "works",
    ];

    #[test]
    fn an_encrypted_library_made_by_refinery_is_carried_over() {
        let dir = tempfile::tempdir().unwrap();
        let key = test_key();
        let path = encrypted_legacy(dir.path(), &key);

        let before = std::fs::read(&path).unwrap();
        assert!(
            Database::open_existing(&path).is_err(),
            "opened without the key"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);

        let db = Database::open_encrypted(&path, &key).unwrap();
        assert_current(&db.conn);
        assert!(!has_history(&db.conn));
        assert_eq!(count(&db.conn, "books"), 1);
    }
}
