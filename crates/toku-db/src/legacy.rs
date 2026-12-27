//! Temporary (kafkade-core D3): remove once no library from before the migration runner can
//! exist.
//!
//! Builds before toku moved to kafkade-core's migration runner recorded their progress in
//! `refinery`'s `refinery_schema_history` table. This recognises such a file, so it can be
//! carried over once (`database.rs`) and inspected before that (`library_check.rs`).

use kafkade_store::Migration;
use rusqlite::{Connection, OptionalExtension};

/// The table `refinery` kept its history in.
pub(crate) const HISTORY_TABLE: &str = "refinery_schema_history";

/// A legacy history that belongs to the set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LegacyHistory {
    /// At step `k`, which the set knows.
    InRange(u32),
    /// At step `k`, past the set's last: made by a newer build.
    Ahead(u32),
}

/// Whether `conn` holds a legacy history for the set whose steps are `steps` and whose first
/// tables are `tables` (specs/003-licence-migration-runner, data model, "A library's state on
/// open"): the set's tables exist, and
/// the history has rows for exactly steps 1 to k, each named as the set names that step
/// wherever the set has it. `None` for anything else, such as no history, an empty or gapped
/// one, or another set's file. Reads only.
///
/// The tables tell the library and the sync server apart at step 1, where both are named
/// `initial_schema`.
pub(crate) fn legacy_history(
    conn: &Connection,
    steps: &[Migration],
    tables: &[&str],
) -> rusqlite::Result<Option<LegacyHistory>> {
    if !table_exists(conn, HISTORY_TABLE)? {
        return Ok(None);
    }
    for table in tables {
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
        if let Some(known) = steps.get(last as usize - 1)
            && name.as_deref() != Some(known.name)
        {
            return Ok(None);
        }
    }
    Ok(match last {
        0 => None,
        k if k as usize <= steps.len() => Some(LegacyHistory::InRange(k)),
        k => Some(LegacyHistory::Ahead(k)),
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
