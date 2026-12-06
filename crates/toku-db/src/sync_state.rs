//! Bookkeeping that makes merging order-independent (#284): versions, per-field registers,
//! tombstones, and the clock watermark. Shared by the merge engine (remote ops) and local op
//! emission, so a write materializes the same way on the device that made it and on its peers.

use std::cmp::Ordering;
use std::str::FromStr;

use rusqlite::{OptionalExtension, params};
use toku_core::sync::{HlcTimestamp, SyncOp};
use uuid::Uuid;

use crate::{Database, DbError};

/// The order of two writes: HLC (parsed, never as a string), then op id, so writes with equal
/// HLCs from different devices still have one winner. Stored as `"<hlc> <op_id>"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    pub hlc: HlcTimestamp,
    pub op_id: Uuid,
}

impl Version {
    pub fn of(op: &SyncOp) -> Self {
        Self {
            hlc: op.hlc.clone(),
            op_id: op.op_id,
        }
    }

    pub fn encode(&self) -> String {
        format!("{} {}", self.hlc.to_canonical(), self.op_id)
    }

    /// `None` for values written before versions existed (a bare HLC); such a register loses
    /// to any versioned write.
    pub fn decode(value: &str) -> Option<Self> {
        let (hlc, op_id) = value.rsplit_once(' ')?;
        Some(Self {
            hlc: HlcTimestamp::from_str(hlc).ok()?,
            op_id: Uuid::parse_str(op_id).ok()?,
        })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (&self.hlc, self.op_id).cmp(&(&other.hlc, other.op_id))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The version held by a register (`sync_entity_hlc`), if any.
pub(crate) fn register(
    db: &Database,
    entity_type: &str,
    entity_id: &str,
    field: &str,
) -> Result<Option<Version>, DbError> {
    let value: Option<String> = db
        .conn
        .query_row(
            "SELECT sync_hlc FROM sync_entity_hlc
             WHERE entity_type = ?1 AND entity_id = ?2 AND field_name = ?3",
            params![entity_type, entity_id, field],
            |r| r.get(0),
        )
        .optional()?;
    Ok(value.as_deref().and_then(Version::decode))
}

/// Advance a register to `version` if it is newer than what the register holds. Returns
/// whether it did (the write wins).
pub(crate) fn advance_register(
    db: &Database,
    entity_type: &str,
    entity_id: &str,
    field: &str,
    version: &Version,
    device_id: &Uuid,
) -> Result<bool, DbError> {
    if let Some(current) = register(db, entity_type, entity_id, field)?
        && current >= *version
    {
        return Ok(false);
    }
    db.conn.execute(
        "INSERT INTO sync_entity_hlc (entity_type, entity_id, field_name, sync_hlc, device_id)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (entity_type, entity_id, field_name)
         DO UPDATE SET sync_hlc = ?4, device_id = ?5",
        params![
            entity_type,
            entity_id,
            field,
            version.encode(),
            device_id.to_string()
        ],
    )?;
    Ok(true)
}

/// Forget every register of an entity (it was deleted for good).
pub(crate) fn clear_registers(
    db: &Database,
    entity_type: &str,
    entity_id: &str,
) -> Result<(), DbError> {
    db.conn.execute(
        "DELETE FROM sync_entity_hlc WHERE entity_type = ?1 AND entity_id = ?2",
        params![entity_type, entity_id],
    )?;
    Ok(())
}

/// The winning delete of an entity, if it was deleted.
pub(crate) fn tombstone(
    db: &Database,
    entity_type: &str,
    entity_id: &str,
) -> Result<Option<(Version, String)>, DbError> {
    let row: Option<(String, String)> = db
        .conn
        .query_row(
            "SELECT version, device_id FROM sync_tombstones
             WHERE entity_type = ?1 AND entity_id = ?2",
            params![entity_type, entity_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(row.and_then(|(v, d)| Version::decode(&v).map(|v| (v, d))))
}

/// Record a delete; the greatest version wins. Returns the winning delete.
pub(crate) fn record_tombstone(
    db: &Database,
    entity_type: &str,
    entity_id: &str,
    version: &Version,
    device_id: &Uuid,
) -> Result<(Version, String), DbError> {
    match tombstone(db, entity_type, entity_id)? {
        Some((current, device)) if current >= *version => Ok((current, device)),
        _ => {
            db.conn.execute(
                "INSERT INTO sync_tombstones (entity_type, entity_id, version, device_id)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (entity_type, entity_id) DO UPDATE SET version = ?3, device_id = ?4",
                params![
                    entity_type,
                    entity_id,
                    version.encode(),
                    device_id.to_string()
                ],
            )?;
            Ok((version.clone(), device_id.to_string()))
        }
    }
}

/// Whether the entity behind a deferral key (`"<type>:<id>"`) exists (deleted or not).
pub(crate) fn entity_present(db: &Database, key: &str) -> Result<bool, DbError> {
    let Some((entity_type, id)) = key.split_once(':') else {
        return Ok(false);
    };
    let table = match entity_type {
        "book" => "books",
        "session" => "reading_sessions",
        "progress" => "reading_progress",
        "note" => "notes",
        "review" => "reviews",
        _ => return Ok(false),
    };
    Ok(db.conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE id = ?1)"),
        [id],
        |r| r.get(0),
    )?)
}

/// The greatest HLC this library has seen. Initialized on first use from every HLC it holds
/// (ops, registers, provenance, tombstones, revisions), parsed rather than compared as strings.
pub(crate) fn watermark(db: &Database) -> Result<Option<HlcTimestamp>, DbError> {
    let stored: Option<String> = db
        .conn
        .query_row("SELECT watermark FROM sync_clock WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()?;
    if let Some(value) = stored {
        return Ok(HlcTimestamp::from_str(&value).ok());
    }
    let mut max: Option<HlcTimestamp> = None;
    for sql in [
        "SELECT hlc FROM sync_ops",
        "SELECT sync_hlc FROM sync_entity_hlc",
        "SELECT sync_hlc FROM metadata_provenance WHERE sync_hlc IS NOT NULL",
        "SELECT version FROM sync_tombstones",
        "SELECT hlc FROM sync_field_revisions",
    ] {
        let mut stmt = db.conn.prepare(sql)?;
        let values = stmt.query_map([], |r| r.get::<_, String>(0))?;
        for value in values {
            let value = value?;
            // Registers and tombstones hold "<hlc> <op_id>"; the others a bare HLC.
            let hlc = value.split(' ').next().unwrap_or_default();
            if let Ok(hlc) = HlcTimestamp::from_str(hlc)
                && max.as_ref().is_none_or(|m| hlc > *m)
            {
                max = Some(hlc);
            }
        }
    }
    if let Some(max) = &max {
        store_watermark(db, max)?;
    }
    Ok(max)
}

/// Raise the watermark to `hlc` if it is greater.
pub(crate) fn observe(db: &Database, hlc: &HlcTimestamp) -> Result<(), DbError> {
    if watermark(db)?.is_none_or(|current| *hlc > current) {
        store_watermark(db, hlc)?;
    }
    Ok(())
}

fn store_watermark(db: &Database, hlc: &HlcTimestamp) -> Result<(), DbError> {
    db.conn.execute(
        "INSERT INTO sync_clock (id, watermark) VALUES (1, ?1)
         ON CONFLICT (id) DO UPDATE SET watermark = ?1",
        [hlc.to_canonical()],
    )?;
    Ok(())
}
