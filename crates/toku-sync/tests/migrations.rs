//! The sync server's migration set on kafkade-core's runner (specs/003-licence-migration-runner):
//! released steps keep their fingerprints, and a database an earlier build made with `refinery`,
//! like a library's files, is refused without being written.

use std::path::{Path, PathBuf};

use rusqlite::Connection;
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
const RELAY_V1: &str = include_str!("../migrations/V1__initial_schema.sql");

/// `refinery_schema_history` as refinery 0.10 wrote it, with a row for step 1.
const REFINERY_HISTORY_AT_ONE: &str = "CREATE TABLE refinery_schema_history(
         version int4 PRIMARY KEY, name VARCHAR(255),
         applied_on VARCHAR(255), checksum VARCHAR(255));
     INSERT INTO refinery_schema_history VALUES (1, 'initial_schema', '', '0');";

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

/// The carry-over was removed on 2026-12-26 (spec 003's revision): a database an earlier build
/// made with `refinery` is unmarked and not empty, so the runner refuses it like any other.
#[test]
fn a_database_made_by_refinery_is_refused_unchanged() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sync.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(RELAY_V1).unwrap();
        conn.execute_batch(REFINERY_HISTORY_AT_ONE).unwrap();
    }
    assert_refused_unchanged(&path);
}

#[test]
fn a_librarys_files_are_refused_unchanged() {
    // A library an earlier build made, at step 1.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(LIBRARY_V1).unwrap();
        conn.execute_batch(REFINERY_HISTORY_AT_ONE).unwrap();
    }
    assert_refused_unchanged(&path);
}
