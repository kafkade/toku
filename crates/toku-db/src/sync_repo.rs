use std::str::FromStr;

use rusqlite::{OptionalExtension, params};
use toku_core::{DeviceIdentity, EntityType, HlcTimestamp, HybridClock, OpType, SyncOp};
use uuid::Uuid;

use crate::merge::{BOOK_FIELDS, BOOK_INTEGER_FIELDS, MergeEngine, entity_key};
use crate::sync_state;
use crate::{Database, DbError};
use toku_core::merge::MergeOutcome;

/// What applying a remote op did.
#[derive(Debug)]
pub struct ApplyReport {
    /// The op's own outcome (`Skipped` with reason "duplicate op" for an op seen before).
    pub outcome: MergeOutcome,
    /// The op had been seen before (applied, or kept waiting); nothing was done.
    pub duplicate: bool,
    /// Waiting ops that were applied because this op made their parent present.
    pub replayed: usize,
    /// Conflicts recorded for review by this op and the ops it replayed.
    pub conflicts: usize,
}

/// What applying waiting ops did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ReplayReport {
    /// Waiting ops that were applied.
    pub applied: usize,
    /// Conflicts they recorded for review.
    pub conflicts: usize,
}

/// Which side of a sync conflict to keep when resolving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictKeep {
    /// Keep this device's local value.
    Local,
    /// Keep the incoming remote value.
    Remote,
}

/// A stored sync conflict awaiting user review.
///
/// Mirrors a row of the `sync_conflicts` table. Conflicts are produced for book fields written
/// concurrently on different devices (`local_*` = the value the library holds, the winner;
/// `remote_*` = the concurrent write that lost) and for note and review edits that collide
/// across devices (`local_*` = this device's value).
#[derive(Debug, Clone)]
pub struct SyncConflict {
    pub id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub field_name: Option<String>,
    pub local_value: Option<String>,
    pub remote_value: Option<String>,
    pub local_hlc: String,
    pub remote_hlc: String,
    pub resolved: bool,
    pub resolved_at: Option<String>,
    pub created_at: String,
}

impl SyncConflict {
    /// The value that would remain if the given side is kept.
    pub fn kept_value(&self, keep: ConflictKeep) -> Option<&str> {
        match keep {
            ConflictKeep::Local => self.local_value.as_deref(),
            ConflictKeep::Remote => self.remote_value.as_deref(),
        }
    }
}

/// Sync persistence operations: ops, cursors, and device identity.
pub struct SyncRepository<'a> {
    db: &'a Database,
}

impl<'a> SyncRepository<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    /// Insert a local sync op (already materialized) into the op log, to be pushed.
    pub fn insert_op(&self, op: &SyncOp) -> Result<(), DbError> {
        let fields_json = op.fields.as_ref().map(|v| v.to_string());
        self.db.conn.execute(
            "INSERT INTO sync_ops (op_id, device_id, hlc, entity_type, entity_id,
             op_type, fields_json, checksum, pushed_at, created_at, applied_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, ?9, ?9)",
            params![
                op.op_id.to_string(),
                op.device_id.to_string(),
                op.hlc.to_canonical(),
                op.entity_type.as_str(),
                op.entity_id.to_string(),
                op.op_type.as_str(),
                fields_json,
                op.checksum,
                op.created_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Emit a local sync op for a frontend mutation and stage it for push.
    ///
    /// This is the single choke-point through which every domain mutation
    /// records its op. It is a **no-op when no device identity is configured**,
    /// preserving the offline-first guarantee: op creation never requires sync
    /// setup or network access.
    ///
    /// The op is stamped after every HLC the library has seen (the clock watermark) and is
    /// then applied through the merge engine like a remote op, so the device that made a
    /// change and its peers keep the same bookkeeping (field revisions, registers,
    /// tombstones) and materialize it identically. A book update records, per field, the
    /// revisions it replaces (`_base`): the current winner and this device's own earlier
    /// writes still standing, so later conflicts are only ever between concurrent writes.
    ///
    /// The op is stored in plaintext — `fields` are encrypted later, at push
    /// time (see `toku-sync-client`).
    ///
    /// Errors propagate to the caller so a failed op rolls back the enclosing
    /// transaction: sync correctness must not be silently dropped.
    pub fn emit_local_op(
        &self,
        entity_type: EntityType,
        entity_id: Uuid,
        op_type: OpType,
        fields: Option<serde_json::Value>,
    ) -> Result<(), DbError> {
        let Some(identity) = self.get_device()? else {
            return Ok(());
        };
        let mut fields = fields;
        if entity_type == EntityType::Book
            && op_type == OpType::Update
            && let Some(obj) = fields.as_mut().and_then(|f| f.as_object_mut())
            && !obj.contains_key("_base")
        {
            let book_id = entity_id.to_string();
            let device = identity.device_id.to_string();
            let engine = MergeEngine::new(self.db);
            let mut bases = serde_json::Map::new();
            for field in obj.keys().filter(|k| BOOK_FIELDS.contains(&k.as_str())) {
                let winner = engine.field_winner(&book_id, field)?;
                let mut ids: Vec<String> = engine
                    .heads(&book_id, field)?
                    .into_iter()
                    .filter(|h| {
                        h.device_id == device
                            || Some(&h.version) == winner.as_ref().map(|w| &w.version)
                    })
                    .map(|h| h.version.op_id.to_string())
                    .collect();
                ids.sort();
                if !ids.is_empty() {
                    bases.insert(field.clone(), serde_json::json!(ids));
                }
            }
            if !bases.is_empty() {
                obj.insert("_base".to_string(), serde_json::Value::Object(bases));
            }
        }
        self.emit_op(&identity.device_id, entity_type, entity_id, op_type, fields)
    }

    /// Stamp, log, and apply a local op.
    fn emit_op(
        &self,
        device_id: &Uuid,
        entity_type: EntityType,
        entity_id: Uuid,
        op_type: OpType,
        fields: Option<serde_json::Value>,
    ) -> Result<(), DbError> {
        let hlc = self.next_local_hlc(device_id)?;
        let op = SyncOp::new(*device_id, hlc, entity_type, entity_id, op_type, fields);
        self.insert_op(&op)?;
        if let MergeOutcome::Deferred { waiting_for } = MergeEngine::new(self.db).apply_op(&op)? {
            // The change itself is in place; keep the bookkeeping for when the parent arrives.
            self.db.conn.execute(
                "UPDATE sync_ops SET waiting_for = ?1, applied_at = NULL WHERE op_id = ?2",
                params![waiting_for, op.op_id.to_string()],
            )?;
        }
        Ok(())
    }

    /// The next local HLC: after every HLC the library has seen (the durable watermark, which
    /// includes ops pulled or seeded), so a local write never sorts before state it replaces,
    /// even with a slow clock.
    fn next_local_hlc(&self, device_id: &Uuid) -> Result<HlcTimestamp, DbError> {
        let mut clock = HybridClock::new(device_id);
        let hlc = match sync_state::watermark(self.db)? {
            Some(seen) => clock.update(&seen),
            None => clock.now(),
        };
        sync_state::observe(self.db, &hlc)?;
        Ok(hlc)
    }

    // -----------------------------------------------------------------------
    // Applying remote ops
    // -----------------------------------------------------------------------

    /// Apply an op received from another device, exactly once, in one transaction.
    ///
    /// An op seen before (applied, or waiting) does nothing. An op whose parent isn't here is
    /// kept (`waiting_for`) and applied when the parent arrives. An op that creates an entity
    /// applies the ops waiting for it. Any error rolls back everything this call did, the op
    /// itself included, so retrying applies it from scratch.
    pub fn apply_remote_op(&self, op: &SyncOp) -> Result<ApplyReport, DbError> {
        let guard = crate::reading::SavepointGuard::begin(&self.db.conn)?;
        let fields_json = op.fields.as_ref().map(|v| v.to_string());
        let inserted = self.db.conn.execute(
            "INSERT OR IGNORE INTO sync_ops (op_id, device_id, hlc, entity_type, entity_id,
             op_type, fields_json, checksum, pushed_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                op.op_id.to_string(),
                op.device_id.to_string(),
                op.hlc.to_canonical(),
                op.entity_type.as_str(),
                op.entity_id.to_string(),
                op.op_type.as_str(),
                fields_json,
                op.checksum,
                chrono::Utc::now().to_rfc3339(),
                op.created_at.to_rfc3339(),
            ],
        )?;
        if inserted == 0 {
            guard.release()?;
            return Ok(ApplyReport {
                outcome: MergeOutcome::Skipped {
                    reason: "duplicate op",
                },
                duplicate: true,
                replayed: 0,
                conflicts: 0,
            });
        }
        sync_state::observe(self.db, &op.hlc)?;
        let mut replay = ReplayReport::default();
        let outcome = self.process(op, &mut replay)?;
        guard.release()?;
        Ok(ApplyReport {
            conflicts: outcome.conflicts().len() + replay.conflicts,
            outcome,
            duplicate: false,
            replayed: replay.applied,
        })
    }

    /// Merge a logged op and record what happened; then apply what was waiting for it.
    fn process(&self, op: &SyncOp, replay: &mut ReplayReport) -> Result<MergeOutcome, DbError> {
        let outcome = MergeEngine::new(self.db).apply_op(op)?;
        let op_id = op.op_id.to_string();
        if let MergeOutcome::Deferred { waiting_for } = &outcome {
            self.db.conn.execute(
                "UPDATE sync_ops SET waiting_for = ?1 WHERE op_id = ?2",
                params![waiting_for, op_id],
            )?;
            return Ok(outcome);
        }
        self.db.conn.execute(
            "UPDATE sync_ops SET applied_at = ?1, waiting_for = NULL WHERE op_id = ?2",
            params![chrono::Utc::now().to_rfc3339(), op_id],
        )?;
        let creates = matches!(
            op.entity_type,
            EntityType::Book
                | EntityType::Session
                | EntityType::Progress
                | EntityType::Note
                | EntityType::Review
        ) && op.op_type == OpType::Create;
        if creates {
            let key = entity_key(op.entity_type.as_str(), &op.entity_id.to_string());
            self.replay(&key, replay)?;
        }
        Ok(outcome)
    }

    /// Apply the ops waiting for `key` (if it is present), adding to `report`.
    fn replay(&self, key: &str, report: &mut ReplayReport) -> Result<(), DbError> {
        if !sync_state::entity_present(self.db, key)? {
            return Ok(());
        }
        let waiting = self.ops_where("waiting_for = ?1", &[&key])?;
        for op in waiting {
            self.db.conn.execute(
                "UPDATE sync_ops SET waiting_for = NULL WHERE op_id = ?1",
                [op.op_id.to_string()],
            )?;
            let outcome = self.process(&op, report)?;
            if outcome.was_applied() {
                report.applied += 1;
            }
            report.conflicts += outcome.conflicts().len();
        }
        Ok(())
    }

    /// Apply every waiting op whose parent is now present, however it arrived (a pull, a
    /// snapshot, a backfill).
    pub fn replay_ready_deferred(&self) -> Result<ReplayReport, DbError> {
        let guard = crate::reading::SavepointGuard::begin(&self.db.conn)?;
        let keys: Vec<String> = {
            let mut stmt = self.db.conn.prepare(
                "SELECT DISTINCT waiting_for FROM sync_ops WHERE waiting_for IS NOT NULL",
            )?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<Result<_, _>>()?
        };
        let mut report = ReplayReport::default();
        for key in keys {
            self.replay(&key, &mut report)?;
        }
        guard.release()?;
        Ok(report)
    }

    /// Ops kept until their parent arrives.
    pub fn count_deferred_ops(&self) -> Result<i64, DbError> {
        Ok(self.db.conn.query_row(
            "SELECT COUNT(*) FROM sync_ops WHERE waiting_for IS NOT NULL",
            [],
            |r| r.get(0),
        )?)
    }

    /// Logged ops matching `condition` (SQL over `sync_ops`), in HLC order.
    fn ops_where(
        &self,
        condition: &str,
        args: &[&dyn rusqlite::types::ToSql],
    ) -> Result<Vec<SyncOp>, DbError> {
        let mut stmt = self.db.conn.prepare(&format!(
            "SELECT op_id, device_id, hlc, entity_type, entity_id,
                    op_type, fields_json, checksum, created_at
             FROM sync_ops WHERE {condition} ORDER BY hlc ASC, op_id ASC"
        ))?;
        let rows = stmt
            .query_map(args, |row| {
                Ok(SyncOpRow {
                    op_id_str: row.get(0)?,
                    device_id_str: row.get(1)?,
                    hlc_str: row.get(2)?,
                    entity_type_str: row.get(3)?,
                    entity_id_str: row.get(4)?,
                    op_type_str: row.get(5)?,
                    fields_json: row.get(6)?,
                    checksum: row.get(7)?,
                    created_at_str: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rows.into_iter().map(|r| r.into_sync_op()).collect()
    }

    /// Get all ops that have not been pushed yet, ordered by HLC.
    pub fn get_unpushed_ops(&self) -> Result<Vec<SyncOp>, DbError> {
        let mut stmt = self.db.conn.prepare(
            "SELECT op_id, device_id, hlc, entity_type, entity_id,
                    op_type, fields_json, checksum, created_at
             FROM sync_ops
             WHERE pushed_at IS NULL
             ORDER BY hlc ASC",
        )?;

        let ops = stmt
            .query_map([], |row| {
                let op_id_str: String = row.get(0)?;
                let device_id_str: String = row.get(1)?;
                let hlc_str: String = row.get(2)?;
                let entity_type_str: String = row.get(3)?;
                let entity_id_str: String = row.get(4)?;
                let op_type_str: String = row.get(5)?;
                let fields_json: Option<String> = row.get(6)?;
                let checksum: String = row.get(7)?;
                let created_at_str: String = row.get(8)?;

                Ok(SyncOpRow {
                    op_id_str,
                    device_id_str,
                    hlc_str,
                    entity_type_str,
                    entity_id_str,
                    op_type_str,
                    fields_json,
                    checksum,
                    created_at_str,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        ops.into_iter().map(|r| r.into_sync_op()).collect()
    }

    /// Mark the given ops as pushed (set pushed_at to now).
    pub fn mark_ops_pushed(&self, op_ids: &[Uuid]) -> Result<u64, DbError> {
        if op_ids.is_empty() {
            return Ok(0);
        }
        let now = chrono::Utc::now().to_rfc3339();
        let placeholders: Vec<String> = op_ids.iter().map(|_| "?".to_string()).collect();
        let sql = format!(
            "UPDATE sync_ops SET pushed_at = ?1 WHERE op_id IN ({})",
            placeholders.join(", ")
        );

        let mut stmt = self.db.conn.prepare(&sql)?;
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = vec![Box::new(now)];
        for id in op_ids {
            param_values.push(Box::new(id.to_string()));
        }
        let refs: Vec<&dyn rusqlite::types::ToSql> =
            param_values.iter().map(|b| b.as_ref()).collect();
        let count = stmt.execute(refs.as_slice())?;
        Ok(count as u64)
    }

    /// Get the current device identity, if one has been set.
    pub fn get_device(&self) -> Result<Option<DeviceIdentity>, DbError> {
        let result = self
            .db
            .conn
            .query_row(
                "SELECT device_id, device_name, created_at FROM sync_device LIMIT 1",
                [],
                |row| {
                    let id_str: String = row.get(0)?;
                    let name: String = row.get(1)?;
                    let created_str: String = row.get(2)?;
                    Ok((id_str, name, created_str))
                },
            )
            .optional()?;

        match result {
            Some((id_str, name, created_str)) => {
                let device_id = Uuid::parse_str(&id_str)
                    .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
                let created_at = chrono::DateTime::parse_from_rfc3339(&created_str)
                    .map(|dt| dt.with_timezone(&chrono::Utc))
                    .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
                Ok(Some(DeviceIdentity {
                    device_id,
                    device_name: name,
                    created_at,
                }))
            }
            None => Ok(None),
        }
    }

    /// Get or create the device identity. If no device exists, create one
    /// with the given name.
    pub fn get_or_create_device(&self, name: &str) -> Result<DeviceIdentity, DbError> {
        if let Some(existing) = self.get_device()? {
            return Ok(existing);
        }

        let device = DeviceIdentity::new(name);
        self.db.conn.execute(
            "INSERT INTO sync_device (device_id, device_name, created_at) VALUES (?1, ?2, ?3)",
            params![
                device.device_id.to_string(),
                device.device_name,
                device.created_at.to_rfc3339(),
            ],
        )?;
        Ok(device)
    }

    /// Get or create the device identity using an explicit `device_id`.
    ///
    /// Used during sync init so the local device identity matches the
    /// server-assigned device id. This keeps emitted ops (which carry this
    /// id) consistent with the server's "exclude own device" pull filter,
    /// preventing a device from pulling back its own ops.
    pub fn get_or_create_device_with_id(
        &self,
        device_id: Uuid,
        name: &str,
    ) -> Result<DeviceIdentity, DbError> {
        if let Some(existing) = self.get_device()? {
            return Ok(existing);
        }

        let device = DeviceIdentity {
            device_id,
            device_name: name.to_string(),
            created_at: chrono::Utc::now(),
        };
        self.db.conn.execute(
            "INSERT INTO sync_device (device_id, device_name, created_at) VALUES (?1, ?2, ?3)",
            params![
                device.device_id.to_string(),
                device.device_name,
                device.created_at.to_rfc3339(),
            ],
        )?;
        Ok(device)
    }

    /// Get a sync cursor value by key ("push_cursor" or "pull_cursor").
    pub fn get_cursor(&self, key: &str) -> Result<Option<String>, DbError> {
        let result = self
            .db
            .conn
            .query_row(
                "SELECT value FROM sync_cursors WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()?;
        Ok(result)
    }

    /// Set a sync cursor value (upsert).
    pub fn set_cursor(&self, key: &str, value: &str) -> Result<(), DbError> {
        self.db.conn.execute(
            "INSERT INTO sync_cursors (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Clear a sync cursor so the next sync starts from scratch. Used by
    /// `toku sync bootstrap --reset-cursor` to force a full re-pull.
    pub fn clear_cursor(&self, key: &str) -> Result<(), DbError> {
        self.db
            .conn
            .execute("DELETE FROM sync_cursors WHERE key = ?1", params![key])?;
        Ok(())
    }

    /// Record that this device has completed its initial sync bootstrap
    /// (backfill on first opt-in, or restore on new-device enroll / deferred
    /// login). Device-local; never synced. See ADR-013 (D3).
    pub fn mark_bootstrapped(&self) -> Result<(), DbError> {
        self.db.conn.execute(
            "UPDATE sync_device SET bootstrapped_at = ?1 WHERE bootstrapped_at IS NULL",
            params![chrono::Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    /// Whether this device has already completed its initial sync bootstrap.
    /// Returns `false` when no device identity exists yet.
    pub fn is_bootstrapped(&self) -> Result<bool, DbError> {
        let result: Option<Option<String>> = self
            .db
            .conn
            .query_row(
                "SELECT bootstrapped_at FROM sync_device LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(matches!(result, Some(Some(_))))
    }

    /// Count the number of unpushed ops.
    pub fn count_unpushed_ops(&self) -> Result<i64, DbError> {
        let count: i64 = self.db.conn.query_row(
            "SELECT COUNT(*) FROM sync_ops WHERE pushed_at IS NULL",
            [],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    // -----------------------------------------------------------------------
    // Conflicts
    // -----------------------------------------------------------------------

    /// List all unresolved sync conflicts, oldest first.
    pub fn list_unresolved_conflicts(&self) -> Result<Vec<SyncConflict>, DbError> {
        let mut stmt = self.db.conn.prepare(
            "SELECT id, entity_type, entity_id, field_name, local_value, remote_value,
                    local_hlc, remote_hlc, resolved, resolved_at, created_at
             FROM sync_conflicts
             WHERE resolved = 0
             ORDER BY created_at ASC",
        )?;
        let conflicts = stmt
            .query_map([], Self::map_conflict_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(conflicts)
    }

    /// Fetch a single conflict by id.
    pub fn get_conflict(&self, id: &str) -> Result<Option<SyncConflict>, DbError> {
        let conflict = self
            .db
            .conn
            .query_row(
                "SELECT id, entity_type, entity_id, field_name, local_value, remote_value,
                        local_hlc, remote_hlc, resolved, resolved_at, created_at
                 FROM sync_conflicts WHERE id = ?1",
                params![id],
                Self::map_conflict_row,
            )
            .optional()?;
        Ok(conflict)
    }

    /// Count unresolved conflicts.
    pub fn count_unresolved_conflicts(&self) -> Result<i64, DbError> {
        let count: i64 = self.db.conn.query_row(
            "SELECT COUNT(*) FROM sync_conflicts WHERE resolved = 0",
            [],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// Resolve a single conflict by keeping the local or remote value.
    ///
    /// Applies the chosen value to the underlying note/review entity, bumps the
    /// per-field HLC, emits a new sync op so the resolution propagates to other
    /// devices, and marks the conflict resolved. A no-op (returns `false`) if the
    /// conflict is missing or already resolved.
    ///
    /// A book conflict's id changes when the current value changes, so a choice made on an
    /// outdated view finds nothing and returns `false`. Resolving replaces exactly the two
    /// values the conflict showed.
    pub fn resolve_conflict(&self, id: &str, keep: ConflictKeep) -> Result<bool, DbError> {
        self.atomically(|| {
            let Some(conflict) = self.get_conflict(id)? else {
                return Ok(false);
            };
            if conflict.resolved {
                return Ok(false);
            }

            self.apply_resolution(&conflict, conflict.kept_value(keep))?;
            self.mark_resolved(id)?;
            Ok(true)
        })
    }

    /// Run `f` in one savepoint: everything it writes (the op it emits included) commits, or
    /// nothing does.
    fn atomically<T>(&self, f: impl FnOnce() -> Result<T, DbError>) -> Result<T, DbError> {
        let guard = crate::reading::SavepointGuard::begin(&self.db.conn)?;
        let value = f()?;
        guard.release()?;
        Ok(value)
    }

    fn mark_resolved(&self, id: &str) -> Result<(), DbError> {
        self.db.conn.execute(
            "UPDATE sync_conflicts SET resolved = 1, resolved_at = ?1 WHERE id = ?2",
            params![chrono::Utc::now().to_rfc3339(), id],
        )?;
        Ok(())
    }

    /// Resolve a single conflict with a user-supplied merged value.
    ///
    /// Unlike [`resolve_conflict`], this writes an arbitrary value (rather than
    /// the local or remote side) to the underlying note/review entity, bumps the
    /// per-field HLC, emits a propagating sync op, and marks the conflict
    /// resolved. A no-op (returns `false`) if the conflict is missing or already
    /// resolved. Returns [`DbError::InvalidOperation`] if the value is invalid
    /// for the field (e.g. a non-integer or out-of-range review rating).
    pub fn resolve_conflict_with_value(
        &self,
        id: &str,
        value: Option<&str>,
    ) -> Result<bool, DbError> {
        self.atomically(|| self.resolve_with_value(id, value))
    }

    fn resolve_with_value(&self, id: &str, value: Option<&str>) -> Result<bool, DbError> {
        let Some(conflict) = self.get_conflict(id)? else {
            return Ok(false);
        };
        if conflict.resolved {
            return Ok(false);
        }

        let field = conflict.field_name.as_deref().ok_or_else(|| {
            DbError::InvalidOperation("conflict has no field to resolve".to_string())
        })?;
        let entity_type = EntityType::from_str(&conflict.entity_type)
            .map_err(|_| DbError::InvalidOperation("unknown conflict entity type".to_string()))?;

        // Validate the merged value against the target field's domain.
        if let (EntityType::Review, "rating") = (entity_type, field)
            && let Some(v) = value
        {
            let rating: i64 = v
                .trim()
                .parse()
                .map_err(|_| DbError::InvalidOperation(format!("invalid rating value: {v:?}")))?;
            if !(0..=10).contains(&rating) {
                return Err(DbError::InvalidOperation(format!(
                    "rating must be between 0 and 10, got {rating}"
                )));
            }
        }

        self.apply_resolution(&conflict, value)?;
        self.mark_resolved(id)?;
        Ok(true)
    }

    /// Resolve every unresolved conflict with the same choice. Returns the count resolved.
    pub fn resolve_all_conflicts(&self, keep: ConflictKeep) -> Result<usize, DbError> {
        let ids: Vec<String> = self
            .list_unresolved_conflicts()?
            .into_iter()
            .map(|c| c.id)
            .collect();
        self.resolve_conflicts(&ids, keep)
    }

    /// Resolve the listed conflicts (the ones the user was shown) with the same choice, in one
    /// transaction. Returns how many were resolved: a listed conflict that is gone (resolved, or
    /// replaced because its current value changed) is skipped, and conflicts not listed are
    /// left alone. A book field gets one choice: its current value, or the newest other value
    /// listed for it.
    pub fn resolve_conflicts(&self, ids: &[String], keep: ConflictKeep) -> Result<usize, DbError> {
        self.atomically(|| {
            let mut conflicts = Vec::new();
            for id in ids {
                if let Some(conflict) = self.get_conflict(id)?
                    && !conflict.resolved
                    && !conflicts.iter().any(|c: &SyncConflict| c.id == conflict.id)
                {
                    conflicts.push(conflict);
                }
            }
            // Newest other value first (ties broken by op id), so it is the one kept.
            let mut order = Vec::with_capacity(conflicts.len());
            for conflict in &conflicts {
                let loser: Option<String> = self.db.conn.query_row(
                    "SELECT loser_op_id FROM sync_conflicts WHERE id = ?1",
                    [&conflict.id],
                    |r| r.get(0),
                )?;
                order.push((HlcTimestamp::from_str(&conflict.remote_hlc).ok(), loser));
            }
            let mut indices: Vec<usize> = (0..conflicts.len()).collect();
            indices.sort_by(|&a, &b| order[b].cmp(&order[a]));

            let mut done_fields: Vec<(&str, Option<&str>)> = Vec::new();
            for &i in &indices {
                let conflict = &conflicts[i];
                if conflict.entity_type == EntityType::Book.as_str() {
                    let key = (conflict.entity_id.as_str(), conflict.field_name.as_deref());
                    if done_fields.contains(&key) {
                        continue;
                    }
                    done_fields.push(key);
                    let group: Vec<&SyncConflict> = conflicts
                        .iter()
                        .filter(|c| {
                            c.entity_type == conflict.entity_type
                                && (c.entity_id.as_str(), c.field_name.as_deref()) == key
                        })
                        .collect();
                    self.resolve_book_conflicts(&group, conflict.kept_value(keep))?;
                } else {
                    self.apply_resolution(conflict, conflict.kept_value(keep))?;
                }
            }
            for conflict in &conflicts {
                self.mark_resolved(&conflict.id)?;
            }
            Ok(conflicts.len())
        })
    }

    /// Write the given value into the live entity, bump its HLC, and emit a
    /// propagating sync op. Best-effort: if no device identity exists yet, the
    /// entity value is still updated but no op is generated.
    fn apply_resolution(
        &self,
        conflict: &SyncConflict,
        value: Option<&str>,
    ) -> Result<(), DbError> {
        let field = conflict.field_name.as_deref().ok_or_else(|| {
            DbError::InvalidOperation("conflict has no field to resolve".to_string())
        })?;

        let entity_type = EntityType::from_str(&conflict.entity_type)
            .map_err(|_| DbError::InvalidOperation("unknown conflict entity type".to_string()))?;
        if entity_type == EntityType::Book {
            return self.resolve_book_conflicts(&[conflict], value);
        }
        let entity_uuid = Uuid::parse_str(&conflict.entity_id)
            .map_err(|e| DbError::InvalidOperation(e.to_string()))?;

        let device = self.get_device()?;
        let (hlc_canonical, device_id_str) = match &device {
            Some(identity) => (
                self.next_local_hlc(&identity.device_id)?.to_canonical(),
                identity.device_id.to_string(),
            ),
            None => (String::new(), String::new()),
        };

        let now = chrono::Utc::now().to_rfc3339();

        // Build the fields payload for the propagating op (typed per field).
        let field_value = match (entity_type, field) {
            (EntityType::Review, "rating") => match value {
                Some(v) => serde_json::json!(v.parse::<i64>().ok()),
                None => serde_json::Value::Null,
            },
            _ => match value {
                Some(v) => serde_json::json!(v),
                None => serde_json::Value::Null,
            },
        };

        match (entity_type, field) {
            (EntityType::Note, "content") => {
                self.db.conn.execute(
                    "UPDATE notes SET content = ?1, updated_at = ?2 WHERE id = ?3",
                    params![value.unwrap_or(""), now, conflict.entity_id],
                )?;
            }
            (EntityType::Review, "content") => {
                self.db.conn.execute(
                    "UPDATE reviews SET content = ?1, updated_at = ?2 WHERE id = ?3",
                    params![value, now, conflict.entity_id],
                )?;
            }
            (EntityType::Review, "rating") => {
                let rating: Option<i64> = value.and_then(|v| v.parse().ok());
                self.db.conn.execute(
                    "UPDATE reviews SET rating = ?1, updated_at = ?2 WHERE id = ?3",
                    params![rating, now, conflict.entity_id],
                )?;
            }
            _ => {
                return Err(DbError::InvalidOperation(format!(
                    "cannot resolve conflict for {}.{field}",
                    conflict.entity_type
                )));
            }
        }

        if let Some(identity) = device {
            self.db.conn.execute(
                "INSERT INTO sync_entity_hlc (entity_type, entity_id, field_name, sync_hlc, device_id)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (entity_type, entity_id, field_name)
                 DO UPDATE SET sync_hlc = ?4, device_id = ?5",
                params![
                    conflict.entity_type,
                    conflict.entity_id,
                    field,
                    hlc_canonical,
                    device_id_str
                ],
            )?;

            let hlc = HlcTimestamp::from_str(&hlc_canonical)
                .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
            let op = SyncOp::new(
                identity.device_id,
                hlc,
                entity_type,
                entity_uuid,
                OpType::Update,
                Some(serde_json::json!({ field: field_value })),
            );
            self.insert_op(&op)?;
        }

        Ok(())
    }

    /// Resolve book conflicts of one field with `value`: a book update from this device whose
    /// `_base` names the current value and the other values the conflicts listed. Values that
    /// arrived since (not shown) stay listed, against the new value.
    fn resolve_book_conflicts(
        &self,
        conflicts: &[&SyncConflict],
        value: Option<&str>,
    ) -> Result<(), DbError> {
        let first = conflicts
            .first()
            .ok_or_else(|| DbError::InvalidOperation("no book conflict to resolve".to_string()))?;
        let field = first.field_name.as_deref().unwrap_or_default();
        if !BOOK_FIELDS.contains(&field) {
            return Err(DbError::InvalidOperation(format!(
                "cannot resolve conflict for book.{field}"
            )));
        }
        let book_id = Uuid::parse_str(&first.entity_id)
            .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
        let Some(identity) = self.get_device()? else {
            return Err(DbError::InvalidOperation(
                "book conflicts can only be resolved with sync set up".to_string(),
            ));
        };
        let typed = match value {
            None => serde_json::Value::Null,
            Some(v) if BOOK_INTEGER_FIELDS.contains(&field) => {
                serde_json::json!(v.trim().parse::<i64>().map_err(|_| {
                    DbError::InvalidOperation(format!("invalid {field} value: {v:?}"))
                })?)
            }
            Some(v) => serde_json::json!(v),
        };
        let mut bases: Vec<String> = Vec::new();
        for conflict in conflicts {
            let (loser, winner): (Option<String>, Option<String>) = self.db.conn.query_row(
                "SELECT loser_op_id, winner_op_id FROM sync_conflicts WHERE id = ?1",
                [&conflict.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            bases.extend(loser.into_iter().chain(winner));
        }
        bases.sort();
        bases.dedup();
        self.emit_op(
            &identity.device_id,
            EntityType::Book,
            book_id,
            OpType::Update,
            Some(serde_json::json!({ field: typed, "_base": { field: bases } })),
        )
    }

    fn map_conflict_row(row: &rusqlite::Row) -> rusqlite::Result<SyncConflict> {
        Ok(SyncConflict {
            id: row.get(0)?,
            entity_type: row.get(1)?,
            entity_id: row.get(2)?,
            field_name: row.get(3)?,
            local_value: row.get(4)?,
            remote_value: row.get(5)?,
            local_hlc: row.get(6)?,
            remote_hlc: row.get(7)?,
            resolved: row.get::<_, i64>(8)? != 0,
            resolved_at: row.get(9)?,
            created_at: row.get(10)?,
        })
    }
}

/// Internal helper for deserializing rows before parsing UUIDs/HLC.
struct SyncOpRow {
    op_id_str: String,
    device_id_str: String,
    hlc_str: String,
    entity_type_str: String,
    entity_id_str: String,
    op_type_str: String,
    fields_json: Option<String>,
    checksum: String,
    created_at_str: String,
}

impl SyncOpRow {
    fn into_sync_op(self) -> Result<SyncOp, DbError> {
        let op_id = Uuid::parse_str(&self.op_id_str)
            .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
        let device_id = Uuid::parse_str(&self.device_id_str)
            .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
        let hlc: HlcTimestamp = self
            .hlc_str
            .parse()
            .map_err(|e: toku_core::TokuError| DbError::InvalidOperation(e.to_string()))?;
        let entity_type: EntityType = self
            .entity_type_str
            .parse()
            .map_err(|e: toku_core::TokuError| DbError::InvalidOperation(e.to_string()))?;
        let entity_id = Uuid::parse_str(&self.entity_id_str)
            .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
        let op_type: OpType = self
            .op_type_str
            .parse()
            .map_err(|e: toku_core::TokuError| DbError::InvalidOperation(e.to_string()))?;
        let fields = self
            .fields_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
        let created_at = chrono::DateTime::parse_from_rfc3339(&self.created_at_str)
            .map(|dt| dt.with_timezone(&chrono::Utc))
            .map_err(|e| DbError::InvalidOperation(e.to_string()))?;

        Ok(SyncOp {
            v: 1,
            op_id,
            device_id,
            hlc,
            entity_type,
            entity_id,
            op_type,
            fields,
            encrypted: None,
            checksum: self.checksum,
            created_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toku_core::HybridClock;

    fn test_db() -> Database {
        Database::open_in_memory().unwrap()
    }

    fn test_device() -> Uuid {
        Uuid::parse_str("01972123-abcd-7000-8000-000000000001").unwrap()
    }

    fn make_op(clock: &mut HybridClock, entity_type: EntityType, op_type: OpType) -> SyncOp {
        let hlc = clock.now();
        SyncOp::new(
            test_device(),
            hlc,
            entity_type,
            Uuid::now_v7(),
            op_type,
            Some(serde_json::json!({"title": "Dune"})),
        )
    }

    #[test]
    fn insert_and_query_unpushed() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        let mut clock = HybridClock::new(&test_device());

        let op = make_op(&mut clock, EntityType::Book, OpType::Create);
        repo.insert_op(&op).unwrap();

        let unpushed = repo.get_unpushed_ops().unwrap();
        assert_eq!(unpushed.len(), 1);
        assert_eq!(unpushed[0].op_id, op.op_id);
        assert_eq!(unpushed[0].entity_type, EntityType::Book);
        assert_eq!(unpushed[0].op_type, OpType::Create);
        assert!(unpushed[0].verify_checksum());
    }

    #[test]
    fn mark_ops_pushed_excludes_from_unpushed() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        let mut clock = HybridClock::new(&test_device());

        let op1 = make_op(&mut clock, EntityType::Book, OpType::Create);
        let op2 = make_op(&mut clock, EntityType::Book, OpType::Update);
        repo.insert_op(&op1).unwrap();
        repo.insert_op(&op2).unwrap();

        assert_eq!(repo.count_unpushed_ops().unwrap(), 2);

        let marked = repo.mark_ops_pushed(&[op1.op_id]).unwrap();
        assert_eq!(marked, 1);

        let unpushed = repo.get_unpushed_ops().unwrap();
        assert_eq!(unpushed.len(), 1);
        assert_eq!(unpushed[0].op_id, op2.op_id);
    }

    #[test]
    fn mark_ops_pushed_empty_ids() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        let marked = repo.mark_ops_pushed(&[]).unwrap();
        assert_eq!(marked, 0);
    }

    #[test]
    fn device_identity_get_or_create() {
        let db = test_db();
        let repo = SyncRepository::new(&db);

        assert!(repo.get_device().unwrap().is_none());

        let dev = repo.get_or_create_device("Test Laptop").unwrap();
        assert_eq!(dev.device_name, "Test Laptop");

        // Second call returns the same device
        let dev2 = repo.get_or_create_device("Different Name").unwrap();
        assert_eq!(dev2.device_id, dev.device_id);
        assert_eq!(dev2.device_name, "Test Laptop"); // original name preserved
    }

    #[test]
    fn cursor_get_set_roundtrip() {
        let db = test_db();
        let repo = SyncRepository::new(&db);

        assert!(repo.get_cursor("push_cursor").unwrap().is_none());

        repo.set_cursor("push_cursor", "op-123").unwrap();
        assert_eq!(
            repo.get_cursor("push_cursor").unwrap().as_deref(),
            Some("op-123")
        );

        // Upsert overwrites
        repo.set_cursor("push_cursor", "op-456").unwrap();
        assert_eq!(
            repo.get_cursor("push_cursor").unwrap().as_deref(),
            Some("op-456")
        );
    }

    #[test]
    fn unpushed_ops_ordered_by_hlc() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        let mut clock = HybridClock::new(&test_device());

        let op1 = make_op(&mut clock, EntityType::Book, OpType::Create);
        let op2 = make_op(&mut clock, EntityType::Session, OpType::Create);
        let op3 = make_op(&mut clock, EntityType::Book, OpType::Update);

        // Insert out of order
        repo.insert_op(&op3).unwrap();
        repo.insert_op(&op1).unwrap();
        repo.insert_op(&op2).unwrap();

        let unpushed = repo.get_unpushed_ops().unwrap();
        assert_eq!(unpushed.len(), 3);
        // Verify HLC ordering
        assert!(unpushed[0].hlc < unpushed[1].hlc);
        assert!(unpushed[1].hlc < unpushed[2].hlc);
    }

    #[test]
    fn sync_op_delete_no_fields() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        let mut clock = HybridClock::new(&test_device());

        let hlc = clock.now();
        let op = SyncOp::new(
            test_device(),
            hlc,
            EntityType::Book,
            Uuid::now_v7(),
            OpType::Delete,
            None,
        );
        repo.insert_op(&op).unwrap();

        let unpushed = repo.get_unpushed_ops().unwrap();
        assert_eq!(unpushed.len(), 1);
        assert!(unpushed[0].fields.is_none());
        assert!(unpushed[0].verify_checksum());
    }

    #[test]
    fn migration_is_backward_compatible() {
        // Opening a new in-memory DB runs all migrations including V12.
        // If any migration fails, open_in_memory() would return an error.
        let db = test_db();
        // Verify sync tables exist
        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM sync_ops", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);

        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM sync_cursors", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);

        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM sync_device", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    // ── Conflict tests ──────────────────────────────────────────────

    fn seed_book_and_note(db: &Database, note_id: &str, content: &str) {
        let now = "2026-06-15T10:00:00Z";
        db.conn
            .execute(
                "INSERT INTO books (id, title, created_at, updated_at)
                 VALUES (?1, 'Dune', ?2, ?2)",
                params!["01972123-aaaa-7000-8000-000000000abc", now],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO notes (id, book_id, content, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![
                    note_id,
                    "01972123-aaaa-7000-8000-000000000abc",
                    content,
                    now
                ],
            )
            .unwrap();
    }

    fn insert_conflict(
        db: &Database,
        id: &str,
        entity_id: &str,
        local: &str,
        remote: &str,
        resolved: bool,
    ) {
        db.conn
            .execute(
                "INSERT INTO sync_conflicts
                 (id, entity_type, entity_id, field_name, local_value, remote_value,
                  local_hlc, remote_hlc, resolved, created_at)
                 VALUES (?1, 'note', ?2, 'content', ?3, ?4, ?5, ?6, ?7,
                         '2026-06-15T10:30:00Z')",
                params![
                    id,
                    entity_id,
                    local,
                    remote,
                    format!("hlc-a-{id}"),
                    format!("hlc-b-{id}"),
                    resolved as i64
                ],
            )
            .unwrap();
    }

    #[test]
    fn list_and_count_unresolved_conflicts() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        let note_id = Uuid::now_v7().to_string();
        seed_book_and_note(&db, &note_id, "remote text");

        insert_conflict(&db, "c1", &note_id, "local text", "remote text", false);
        insert_conflict(&db, "c2", &note_id, "old local", "old remote", true);

        let unresolved = repo.list_unresolved_conflicts().unwrap();
        assert_eq!(unresolved.len(), 1);
        assert_eq!(unresolved[0].id, "c1");
        assert_eq!(repo.count_unresolved_conflicts().unwrap(), 1);
    }

    #[test]
    fn resolve_conflict_keep_local_updates_note_and_emits_op() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        repo.get_or_create_device("test-device").unwrap();

        let note_id = Uuid::now_v7().to_string();
        seed_book_and_note(&db, &note_id, "remote text");
        insert_conflict(&db, "c1", &note_id, "local text", "remote text", false);

        let resolved = repo.resolve_conflict("c1", ConflictKeep::Local).unwrap();
        assert!(resolved);

        // Note content reverted to the kept local value.
        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM notes WHERE id = ?1",
                params![note_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "local text");

        // Conflict marked resolved and excluded from listings.
        assert_eq!(repo.count_unresolved_conflicts().unwrap(), 0);
        let conflict = repo.get_conflict("c1").unwrap().unwrap();
        assert!(conflict.resolved);
        assert!(conflict.resolved_at.is_some());

        // A propagating op was emitted.
        let ops = repo.get_unpushed_ops().unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].entity_type, EntityType::Note);
        assert_eq!(ops[0].op_type, OpType::Update);
    }

    #[test]
    fn resolve_conflict_keep_remote_keeps_remote_value() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        repo.get_or_create_device("test-device").unwrap();

        let note_id = Uuid::now_v7().to_string();
        seed_book_and_note(&db, &note_id, "remote text");
        insert_conflict(&db, "c1", &note_id, "local text", "remote text", false);

        assert!(repo.resolve_conflict("c1", ConflictKeep::Remote).unwrap());

        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM notes WHERE id = ?1",
                params![note_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "remote text");
    }

    #[test]
    fn resolve_all_conflicts_resolves_every_unresolved() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        repo.get_or_create_device("test-device").unwrap();

        let note_id = Uuid::now_v7().to_string();
        seed_book_and_note(&db, &note_id, "remote text");
        insert_conflict(&db, "c1", &note_id, "local 1", "remote 1", false);
        insert_conflict(&db, "c2", &note_id, "local 2", "remote 2", false);

        let count = repo.resolve_all_conflicts(ConflictKeep::Local).unwrap();
        assert_eq!(count, 2);
        assert_eq!(repo.count_unresolved_conflicts().unwrap(), 0);
    }

    #[test]
    fn resolve_missing_or_resolved_conflict_is_noop() {
        let db = test_db();
        let repo = SyncRepository::new(&db);

        assert!(
            !repo
                .resolve_conflict("missing", ConflictKeep::Local)
                .unwrap()
        );

        let note_id = Uuid::now_v7().to_string();
        seed_book_and_note(&db, &note_id, "x");
        insert_conflict(&db, "c1", &note_id, "a", "b", true);
        assert!(!repo.resolve_conflict("c1", ConflictKeep::Local).unwrap());
    }

    fn seed_review(db: &Database, review_id: &str, content: Option<&str>, rating: Option<i64>) {
        let now = "2026-06-15T10:00:00Z";
        db.conn
            .execute(
                "INSERT OR IGNORE INTO books (id, title, created_at, updated_at)
                 VALUES (?1, 'Dune', ?2, ?2)",
                params!["01972123-aaaa-7000-8000-000000000abc", now],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO reviews (id, book_id, content, rating, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![
                    review_id,
                    "01972123-aaaa-7000-8000-000000000abc",
                    content,
                    rating,
                    now
                ],
            )
            .unwrap();
    }

    fn insert_rating_conflict(db: &Database, id: &str, entity_id: &str, local: &str, remote: &str) {
        db.conn
            .execute(
                "INSERT INTO sync_conflicts
                 (id, entity_type, entity_id, field_name, local_value, remote_value,
                  local_hlc, remote_hlc, resolved, created_at)
                 VALUES (?1, 'review', ?2, 'rating', ?3, ?4, ?5, ?6, 0,
                         '2026-06-15T10:30:00Z')",
                params![
                    id,
                    entity_id,
                    local,
                    remote,
                    format!("hlc-a-{id}"),
                    format!("hlc-b-{id}")
                ],
            )
            .unwrap();
    }

    #[test]
    fn resolve_conflict_with_value_updates_note_and_emits_op() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        repo.get_or_create_device("test-device").unwrap();

        let note_id = Uuid::now_v7().to_string();
        seed_book_and_note(&db, &note_id, "remote text");
        insert_conflict(&db, "c1", &note_id, "local text", "remote text", false);

        let resolved = repo
            .resolve_conflict_with_value("c1", Some("merged text"))
            .unwrap();
        assert!(resolved);

        // Note content set to the custom merged value.
        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM notes WHERE id = ?1",
                params![note_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "merged text");

        // Conflict marked resolved and excluded from listings.
        assert_eq!(repo.count_unresolved_conflicts().unwrap(), 0);
        let conflict = repo.get_conflict("c1").unwrap().unwrap();
        assert!(conflict.resolved);
        assert!(conflict.resolved_at.is_some());

        // A propagating op was emitted.
        let ops = repo.get_unpushed_ops().unwrap();
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0].entity_type, EntityType::Note);
        assert_eq!(ops[0].op_type, OpType::Update);
    }

    #[test]
    fn resolve_conflict_with_value_updates_review_rating() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        repo.get_or_create_device("test-device").unwrap();

        let review_id = Uuid::now_v7().to_string();
        seed_review(&db, &review_id, Some("nice"), Some(4));
        insert_rating_conflict(&db, "c1", &review_id, "4", "8");

        assert!(repo.resolve_conflict_with_value("c1", Some("6")).unwrap());

        let rating: i64 = db
            .conn
            .query_row(
                "SELECT rating FROM reviews WHERE id = ?1",
                params![review_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rating, 6);
        assert_eq!(repo.count_unresolved_conflicts().unwrap(), 0);
    }

    #[test]
    fn resolve_conflict_with_invalid_rating_is_rejected() {
        let db = test_db();
        let repo = SyncRepository::new(&db);
        repo.get_or_create_device("test-device").unwrap();

        let review_id = Uuid::now_v7().to_string();
        seed_review(&db, &review_id, Some("nice"), Some(4));
        insert_rating_conflict(&db, "c1", &review_id, "4", "8");

        assert!(repo.resolve_conflict_with_value("c1", Some("99")).is_err());
        assert!(
            repo.resolve_conflict_with_value("c1", Some("notnum"))
                .is_err()
        );
        // Conflict left unresolved after a rejected value.
        assert_eq!(repo.count_unresolved_conflicts().unwrap(), 1);
    }

    #[test]
    fn resolve_with_value_missing_or_resolved_conflict_is_noop() {
        let db = test_db();
        let repo = SyncRepository::new(&db);

        assert!(
            !repo
                .resolve_conflict_with_value("missing", Some("x"))
                .unwrap()
        );

        let note_id = Uuid::now_v7().to_string();
        seed_book_and_note(&db, &note_id, "x");
        insert_conflict(&db, "c1", &note_id, "a", "b", true);
        assert!(
            !repo
                .resolve_conflict_with_value("c1", Some("merged"))
                .unwrap()
        );
    }
}
