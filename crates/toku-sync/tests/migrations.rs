//! The sync server's migration set on kafkade-core's runner (specs/003-licence-migration-runner):
//! released steps keep their fingerprints, a database made by an earlier build (`refinery`) is
//! carried over once, and a library's files are refused without being written.

use std::path::{Path, PathBuf};

use kafkade_store::Progress;
use rusqlite::Connection;
use tempfile::TempDir;
use toku_sync::SYNC_SERVER_MIGRATIONS;
use toku_sync::db::SyncDatabase;

/// The fingerprint of every released step. A released step never changes: add a new step
/// instead, and its fingerprint here in the same change (kafkade-core D2).
const SYNC_SERVER_FINGERPRINTS: &[(u32, u64)] = &[
    (1, 0x840ded874617ea50),
    (2, 0xda624694cdc9dd80),
    (3, 0x07e3383ce5529395),
    (4, 0xea38b34b7e4ddd96),
    (5, 0x067ba90f95555d1c),
    (6, 0xecfef67852664137),
    (7, 0xb07266877ae019aa),
    (8, 0x3a1542e312492978),
    (9, 0x59394029ea646583),
    (10, 0xd6c8fdfa1999c7ee),
];

const LIBRARY_V1: &str = include_str!("../../toku-db/migrations/V1__initial_schema.sql");

fn copy_of(src: &Path) -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sync.db");
    std::fs::copy(src, &path).unwrap();
    (dir, path)
}

fn relay_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/refinery-v10.db")
}

fn library_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../toku-db/tests/fixtures/refinery-v10.db")
}

fn sidecars(path: &Path) -> Vec<PathBuf> {
    ["-wal", "-shm", "-journal"]
        .iter()
        .map(|suffix| PathBuf::from(format!("{}{suffix}", path.display())))
        .filter(|p| p.exists())
        .collect()
}

fn assert_refused_unchanged(path: &Path) -> String {
    let before = std::fs::read(path).unwrap();
    let err = match SyncDatabase::open(path) {
        Ok(_) => panic!("expected {} to be refused", path.display()),
        Err(e) => e.to_string(),
    };
    assert_eq!(std::fs::read(path).unwrap(), before, "the file changed");
    assert!(sidecars(path).is_empty(), "sidecars: {:?}", sidecars(path));
    err
}

fn has_history(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'refinery_schema_history')",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn released_steps_keep_their_fingerprints() {
    let found = SYNC_SERVER_MIGRATIONS.fingerprints();
    for (step, fingerprint) in SYNC_SERVER_FINGERPRINTS {
        let now = found.iter().find(|(s, _)| s == step).map(|(_, f)| *f);
        assert_eq!(now, Some(*fingerprint), "released step {step} changed");
    }
    assert_eq!(
        found.len(),
        SYNC_SERVER_FINGERPRINTS.len(),
        "a new step needs its fingerprint added here"
    );
}

#[test]
fn a_database_made_by_refinery_is_carried_over_once() {
    let (_dir, path) = copy_of(&relay_fixture());
    for _ in 0..2 {
        let db = SyncDatabase::open(&path).unwrap();
        assert_eq!(
            SYNC_SERVER_MIGRATIONS.progress(&db.conn).unwrap(),
            Progress::At { step: 10, last: 10 }
        );
        assert!(!has_history(&db.conn));
        let libraries: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM libraries", [], |r| r.get(0))
            .unwrap();
        assert_eq!(libraries, 1);
    }
}

#[test]
fn a_history_past_the_last_step_is_refused_unchanged() {
    let (_dir, path) = copy_of(&relay_fixture());
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO refinery_schema_history VALUES (11, 'from_a_newer_build', '', '0')",
            [],
        )
        .unwrap();
    }
    let message = assert_refused_unchanged(&path);
    assert!(message.contains("toku-sync-server"), "{message}");
    assert!(message.contains("11"), "{message}");
}

#[test]
fn an_empty_history_is_refused_unchanged() {
    let (_dir, path) = copy_of(&relay_fixture());
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute("DELETE FROM refinery_schema_history", [])
            .unwrap();
    }
    assert_refused_unchanged(&path);
}

#[test]
fn a_librarys_files_are_refused_unchanged() {
    let (_dir, path) = copy_of(&library_fixture());
    assert_refused_unchanged(&path);

    // At step 1 both sets' step is called `initial_schema`; a library has no `libraries` or `ops`.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(LIBRARY_V1).unwrap();
        conn.execute_batch(
            "CREATE TABLE refinery_schema_history(
                 version int4 PRIMARY KEY, name VARCHAR(255),
                 applied_on VARCHAR(255), checksum VARCHAR(255));
             INSERT INTO refinery_schema_history VALUES (1, 'initial_schema', '', '0');",
        )
        .unwrap();
    }
    assert_refused_unchanged(&path);
}
