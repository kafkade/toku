use std::path::Path;

use kafkade_store::{Migration, MigrationSet};
use rusqlite::Connection;

use crate::error::SyncError;

const fn step(step: u32, name: &'static str, sql: &'static str) -> Migration {
    Migration { step, name, sql }
}

/// Every released sync-server migration, in order, numbered as `refinery` numbered them. A
/// released step never changes (its fingerprint is checked in `tests/migrations.rs`).
static SYNC_SERVER_STEPS: &[Migration] = &[
    step(
        1,
        "initial_schema",
        include_str!("../migrations/V1__initial_schema.sql"),
    ),
    step(2, "rekey", include_str!("../migrations/V2__rekey.sql")),
    step(
        3,
        "snapshots",
        include_str!("../migrations/V3__snapshots.sql"),
    ),
    step(
        4,
        "srp_auth",
        include_str!("../migrations/V4__srp_auth.sql"),
    ),
    step(
        5,
        "users_and_admin",
        include_str!("../migrations/V5__users_and_admin.sql"),
    ),
    step(
        6,
        "device_enrollment",
        include_str!("../migrations/V6__device_enrollment.sql"),
    ),
    step(
        7,
        "wrapped_data_key",
        include_str!("../migrations/V7__wrapped_data_key.sql"),
    ),
    step(
        8,
        "relay_migration",
        include_str!("../migrations/V8__relay_migration.sql"),
    ),
    step(
        9,
        "security_hardening",
        include_str!("../migrations/V9__security_hardening.sql"),
    ),
    step(
        10,
        "managed_hardening",
        include_str!("../migrations/V10__managed_hardening.sql"),
    ),
];

/// The sync server's migration set (`toku-sync-server`), run by kafkade-core's migration
/// runner. The name is fixed forever.
pub static SYNC_SERVER_MIGRATIONS: MigrationSet =
    MigrationSet::new(SYNC_SERVER_SET, SYNC_SERVER_STEPS);

const SYNC_SERVER_SET: &str = "toku-sync-server";

fn migration_error(e: impl std::fmt::Display) -> SyncError {
    SyncError::Migration(e.to_string())
}

/// Brings the opened database up to date. Refuses, without writing anything, a file the runner
/// refuses; turns on WAL only after the migrations succeed.
fn migrate(conn: &mut Connection) -> Result<(), SyncError> {
    // Read first, so a file the runner refuses is refused before anything is locked or written.
    SYNC_SERVER_MIGRATIONS
        .progress(conn)
        .map_err(migration_error)?;
    SYNC_SERVER_MIGRATIONS
        .migrate(conn)
        .map_err(migration_error)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    Ok(())
}

/// Server-side SQLite database for sync op storage.
pub struct SyncDatabase {
    pub conn: Connection,
}

impl SyncDatabase {
    /// Open (or create) the database at the given path and run migrations.
    pub fn open(path: &Path) -> Result<Self, SyncError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| SyncError::Internal(format!("failed to create data dir: {e}")))?;
        }

        let mut conn = Connection::open(path)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;

        migrate(&mut conn)?;

        Ok(Self { conn })
    }

    /// Open without running migrations (for per-request connections).
    pub fn open_no_migrate(path: &Path) -> Result<Self, SyncError> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        Ok(Self { conn })
    }
}
