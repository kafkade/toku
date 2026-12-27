//! The library's migration set on kafkade-core's runner (specs/003-licence-migration-runner):
//! released steps keep their fingerprints, and anything that isn't this set's file, such as a
//! library an earlier build made with `refinery`, is refused without being written.

use std::path::{Path, PathBuf};

use kafkade_store::{Migration, MigrationSet};
use rusqlite::Connection;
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

/// A library as an earlier build left it: steps 1 to 10 and `refinery`'s history, unmarked.
fn refinery_library(dir: &Path) -> PathBuf {
    let path = dir.join("library.db");
    let mut conn = Connection::open(&path).unwrap();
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

/// The carry-over was removed on 2026-12-26 (spec 003's revision): a library an earlier build
/// made with `refinery` is unmarked and not empty, so the runner refuses it like any other.
#[test]
fn a_library_made_by_refinery_is_refused_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = refinery_library(dir.path());
    let message = assert_refused_unchanged(&path);
    assert!(!message.contains("Made-Up"), "{message}");
}

#[test]
fn the_relays_files_are_refused_unchanged() {
    // A relay database an earlier build made, at step 1.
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
