use std::path::Path;

use std::time::Duration;

use kafkade_store::{Migration, MigrationSet, StoreError};
use rusqlite::{Connection, OptionalExtension};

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
    match SYNC_SERVER_MIGRATIONS.progress(conn) {
        Err(StoreError::UnmarkedNotEmpty) => legacy::carry_over(conn)?,
        other => {
            other.map_err(migration_error)?;
        }
    }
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

/// Temporary (kafkade-core D3): remove once no sync-server database from before the runner can
/// exist. The same carry-over as the library's (`toku-db`'s `database.rs` and `legacy.rs`), for
/// this set: a database an earlier build made with `refinery` is marked at the step its history
/// reached, and the history is dropped, in one transaction. Anything else is refused before
/// anything is written or locked.
mod legacy {
    use super::*;

    const HISTORY_TABLE: &str = "refinery_schema_history";
    /// The tables the sync server has from its first step. They tell it apart from a library at
    /// step 1, where both steps are named `initial_schema`.
    const TABLES: &[&str] = &["libraries", "ops"];
    const LOCK_WAIT: Duration = Duration::from_secs(5);

    enum History {
        InRange(u32),
        Ahead(u32),
    }

    fn refused(found: Option<u32>) -> SyncError {
        SyncError::Migration(match found {
            Some(step) => format!(
                "migration set {SYNC_SERVER_SET}: an earlier history at step {step}, past this \
                 build's last step"
            ),
            None => format!(
                "migration set {SYNC_SERVER_SET}: an unmarked file whose history isn't this set's"
            ),
        })
    }

    fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
        Ok(conn
            .query_row(
                "SELECT 1 FROM main.sqlite_master WHERE type = 'table' AND name = ?1",
                [name],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    /// The set's tables exist, and the history has rows for exactly steps 1 to k, named as the
    /// set names them wherever the set has the step.
    fn history(conn: &Connection) -> rusqlite::Result<Option<History>> {
        if !table_exists(conn, HISTORY_TABLE)? {
            return Ok(None);
        }
        for table in TABLES {
            if !table_exists(conn, table)? {
                return Ok(None);
            }
        }
        let mut stmt = conn.prepare(&format!(
            "SELECT COALESCE(CAST(version AS INTEGER), 0), name FROM {HISTORY_TABLE} ORDER BY 1"
        ))?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        let mut last = 0u32;
        for row in rows {
            let (version, name) = row?;
            if version != i64::from(last) + 1 {
                return Ok(None);
            }
            last += 1;
            if let Some(known) = SYNC_SERVER_STEPS.get(last as usize - 1)
                && name.as_deref() != Some(known.name)
            {
                return Ok(None);
            }
        }
        Ok(match last {
            0 => None,
            k if k as usize <= SYNC_SERVER_STEPS.len() => Some(History::InRange(k)),
            k => Some(History::Ahead(k)),
        })
    }

    pub(super) fn carry_over(conn: &mut Connection) -> Result<(), SyncError> {
        // One read snapshot, so another opener's carry-over can't land between the reads.
        let snapshot = conn.unchecked_transaction()?;
        let found = history(&snapshot)?;
        snapshot.finish()?;
        match found {
            Some(History::InRange(_)) => {}
            Some(History::Ahead(step)) => return Err(refused(Some(step))),
            None => {
                // Another opener may have carried it over since `progress` was read.
                if SYNC_SERVER_MIGRATIONS.progress(conn).is_ok() {
                    return Ok(());
                }
                return Err(refused(None));
            }
        }
        let previous_wait: i64 = conn.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
        if previous_wait == 0 {
            conn.busy_timeout(LOCK_WAIT)?;
        }
        conn.execute_batch("BEGIN IMMEDIATE")?;
        let result = adopt(conn);
        match result {
            Ok(()) => conn.execute_batch("COMMIT")?,
            Err(_) => {
                if !conn.is_autocommit() {
                    conn.execute_batch("ROLLBACK")?;
                }
            }
        }
        if previous_wait == 0 {
            conn.busy_timeout(Duration::ZERO)?;
        }
        result
    }

    fn adopt(conn: &mut Connection) -> Result<(), SyncError> {
        // Read again under the write lock: another opener may have carried it over first.
        match SYNC_SERVER_MIGRATIONS.progress(conn) {
            Err(StoreError::UnmarkedNotEmpty) => {}
            other => {
                other.map_err(migration_error)?;
                return Ok(());
            }
        }
        let step = match history(conn)? {
            Some(History::InRange(step)) => step,
            Some(History::Ahead(step)) => return Err(refused(Some(step))),
            None => return Err(refused(None)),
        };
        SYNC_SERVER_MIGRATIONS
            .adopt(conn, step)
            .map_err(migration_error)?;
        conn.execute_batch(&format!("DROP TABLE {HISTORY_TABLE}"))?;
        Ok(())
    }
}
