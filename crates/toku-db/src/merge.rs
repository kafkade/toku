//! Entity-specific merge engine for applying sync ops to local state (#284).
//!
//! Merging is **order-independent**: applying the same ops in any order, with duplicates and
//! retries, yields the same library. Every decision depends only on the set of ops seen, never
//! on arrival order or on local state an op didn't write:
//! - **Book fields** — last writer wins per field by [`Version`] (HLC, then op id). Every write
//!   is kept as a revision with the revisions it was based on; concurrent writes that lost are
//!   recorded in `sync_conflicts` for review. No status-transition checks on merge: the state
//!   machine is enforced on the device that makes the change.
//! - **Sessions** — created once; `finished_at`, `rating`, and `notes` are per-field registers.
//!   Sessions are never deleted.
//! - **Progress** — a log of entries (no "only higher values" filter); `session_id` is a
//!   register (entries are relinked to the reading they belong to); deletes win.
//! - **Tags** — membership is a register per (book, tag), so add/remove apply in version order;
//!   the tag's spelling is a register too. A tag's identity is its type and ASCII-lowercased
//!   name, exactly SQLite's `NOCASE`.
//! - **Deletes** leave a tombstone: nothing deleted comes back, whatever arrives later. A book
//!   delete hides the row (later field writes still apply to it, so both orders agree); a
//!   progress delete removes it.
//! - An op whose parent isn't here yet returns [`MergeOutcome::Deferred`]; the caller keeps it
//!   and applies it when the parent arrives ([`crate::SyncRepository::apply_remote_op`]).
//!
//! Notes, reviews, and settings (not synced by the apps) keep their earlier rules, plus
//! deferral of a missing parent.

use rusqlite::{OptionalExtension, params};
use toku_core::merge::{MergeConflict, MergeOutcome};
use toku_core::sync::{EntityType, HlcTimestamp, OpType, SyncOp};
use uuid::Uuid;

use crate::sync_state::{self, Version};
use crate::{Database, DbError};

mod links;
pub(crate) use links::{author_key, identifier_key};

/// Allowed book fields for sync updates. Used as a whitelist to prevent
/// dynamic SQL injection — only these field names may appear in UPDATE
/// statements.
pub(crate) const BOOK_FIELDS: &[&str] = &[
    "title",
    "subtitle",
    "description",
    "page_count",
    "pub_date",
    "language",
    "format",
    "duration_minutes",
    "cover_hash",
    "work_id",
    "status",
    "rating",
    "publisher",
    "read_count",
    // Only in updates: a fill-only Goodreads re-import sets the date added of a book it created
    // (#293). Creates carry `created_at` as the row's own column, not as a field write.
    "created_at",
];

/// Book fields stored as integers (typed when a value is written back from text).
/// Book fields that feed `search_text`.
const SEARCHABLE_FIELDS: &[&str] = &["title", "subtitle", "description"];

pub(crate) const BOOK_INTEGER_FIELDS: &[&str] =
    &["page_count", "duration_minutes", "rating", "read_count"];

/// Session fields that later ops can change.
const SESSION_FIELDS: &[&str] = &["finished_at", "rating", "notes"];

/// The key a deferred op waits on: `"<type>:<id>"`.
pub(crate) fn entity_key(entity_type: &str, id: &str) -> String {
    format!("{entity_type}:{id}")
}

/// A tag's identity for merging: its type and its name folded the way SQLite's `NOCASE` folds
/// (ASCII only), matching `UNIQUE(name COLLATE NOCASE, tag_type)`.
pub(crate) fn tag_key(tag_type: &str, name: &str) -> String {
    format!("{tag_type}:{}", name.to_ascii_lowercase())
}

/// One synced write to a book field.
#[derive(Debug, Clone)]
pub(crate) struct Revision {
    pub version: Version,
    pub device_id: String,
    pub value: Option<String>,
}

/// Applies sync operations to the local database using entity-specific merge strategies.
pub struct MergeEngine<'a> {
    db: &'a Database,
}

impl<'a> MergeEngine<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    /// Apply a sync op to local state.
    ///
    /// Merging is order-independent and idempotent per op; an op whose parent is missing is
    /// [`MergeOutcome::Deferred`]. Run it inside a transaction (see
    /// [`crate::SyncRepository::apply_remote_op`], which also skips duplicates and replays
    /// deferred ops).
    pub fn apply_op(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        match op.entity_type {
            EntityType::Book => self.merge_book(op),
            EntityType::Session => self.merge_session(op),
            EntityType::Progress => self.merge_progress(op),
            EntityType::Tag => self.merge_tag(op),
            EntityType::Note => self.merge_note(op),
            EntityType::Review => self.merge_review(op),
            EntityType::Setting => self.merge_setting(op),
            EntityType::Device => Ok(MergeOutcome::Skipped {
                reason: "device ops handled separately",
            }),
            EntityType::BookAuthor => self.merge_book_author(op),
            EntityType::BookIdentifier => self.merge_book_identifier(op),
            EntityType::Shelf => self.merge_shelf(op),
            EntityType::ShelfBook => self.merge_shelf_book(op),
        }
    }

    fn exists(&self, entity_type: &str, id: &str) -> Result<bool, DbError> {
        sync_state::entity_present(self.db, &entity_key(entity_type, id))
    }

    fn deferred(entity_type: &str, id: &str) -> MergeOutcome {
        MergeOutcome::Deferred {
            waiting_for: entity_key(entity_type, id),
        }
    }

    /// The op's fields as an object, or `None`.
    fn fields(op: &SyncOp) -> Option<&serde_json::Map<String, serde_json::Value>> {
        op.fields.as_ref().and_then(|v| v.as_object())
    }

    // -----------------------------------------------------------------------
    // Book — last writer wins per field, with revisions and conflicts
    // -----------------------------------------------------------------------

    fn merge_book(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        match op.op_type {
            OpType::Create => self.merge_book_create(op),
            OpType::Update => self.merge_book_update(op),
            OpType::Delete => self.merge_book_delete(op),
        }
    }

    fn merge_book_create(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let book_id = op.entity_id.to_string();
        if self.exists("book", &book_id)? {
            // Already here (for example the device's own create): field writes without a base.
            return self.write_book_fields(op);
        }
        let Some(obj) = Self::fields(op) else {
            return Ok(MergeOutcome::Rejected {
                reason: "book create op missing fields".to_string(),
            });
        };

        let text = |k: &str| obj.get(k).and_then(|v| v.as_str());
        let int = |k: &str| obj.get(k).and_then(|v| v.as_i64());
        let created_at = text("created_at")
            .map(str::to_string)
            .unwrap_or_else(|| op.created_at.to_rfc3339());
        self.db.conn.execute(
            "INSERT INTO books (id, title, subtitle, description, page_count, pub_date,
             language, format, duration_minutes, cover_hash, work_id, status, rating,
             created_at, updated_at, publisher, read_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                book_id,
                text("title").unwrap_or("Untitled"),
                text("subtitle"),
                text("description"),
                int("page_count"),
                text("pub_date"),
                text("language"),
                text("format").unwrap_or("physical"),
                int("duration_minutes"),
                text("cover_hash"),
                text("work_id"),
                text("status").unwrap_or("want-to-read"),
                int("rating"),
                created_at,
                op.created_at.to_rfc3339(),
                text("publisher"),
                int("read_count").filter(|n| *n >= 1),
            ],
        )?;
        for field in BOOK_FIELDS.iter().filter(|f| **f != "created_at") {
            if let Some(value) = obj.get(*field) {
                self.add_revision(&book_id, field, op, value_to_sql(value), &[])?;
                self.upsert_provenance(&book_id, field, &op.hlc.to_canonical())?;
            }
        }
        self.refresh_search_text(&op.entity_id)?;
        // Deleted before it arrived: it arrives deleted.
        if let Some((version, device)) = sync_state::tombstone(self.db, "book", &book_id)? {
            self.mark_book_deleted(&book_id, &version, &device)?;
        }
        Ok(MergeOutcome::Applied)
    }

    fn merge_book_update(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        if !self.exists("book", &op.entity_id.to_string())? {
            return Ok(Self::deferred("book", &op.entity_id.to_string()));
        }
        if Self::fields(op).is_none() {
            return Ok(MergeOutcome::Skipped {
                reason: "update op has no fields",
            });
        }
        self.write_book_fields(op)
    }

    /// Record the op's field writes as revisions; write each field whose winner it is; refresh
    /// that field's conflicts. Applies to a deleted book too (hidden), so orders agree.
    fn write_book_fields(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let book_id = op.entity_id.to_string();
        let Some(obj) = Self::fields(op) else {
            return Ok(MergeOutcome::Skipped {
                reason: "update op has no fields",
            });
        };
        let bases = obj.get("_base").and_then(|b| b.as_object());
        let mut won_any = false;
        let mut searchable = false;
        let mut conflicts = Vec::new();
        for (field, value) in obj {
            let field = field.as_str();
            if !BOOK_FIELDS.contains(&field) {
                continue;
            }
            // A create's `created_at` is the row's own column, not a field write.
            if field == "created_at" && op.op_type == OpType::Create {
                continue;
            }
            let field_bases: Vec<String> = bases
                .and_then(|b| b.get(field))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            self.add_revision(&book_id, field, op, value_to_sql(value), &field_bases)?;
            let winner = self.field_winner(&book_id, field)?;
            if winner.as_ref().map(|w| w.version.op_id) == Some(op.op_id) {
                // field is whitelist-validated above.
                self.db.conn.execute(
                    &format!("UPDATE books SET {field} = ?1 WHERE id = ?2"),
                    params![value_to_sql(value), book_id],
                )?;
                self.upsert_provenance(&book_id, field, &op.hlc.to_canonical())?;
                won_any = true;
                searchable |= SEARCHABLE_FIELDS.contains(&field);
            }
            conflicts.extend(self.refresh_conflicts(&book_id, field)?);
        }
        if searchable {
            self.refresh_search_text(&op.entity_id)?;
        }
        self.touch_book(&book_id, &op.hlc)?;
        Ok(match (won_any, conflicts.is_empty()) {
            (true, true) => MergeOutcome::Applied,
            (true, false) => MergeOutcome::AppliedWithConflicts(conflicts),
            (false, true) => MergeOutcome::Skipped {
                reason: "a newer write holds these fields",
            },
            (false, false) => MergeOutcome::SkippedWithConflicts(conflicts),
        })
    }

    fn merge_book_delete(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let book_id = op.entity_id.to_string();
        let (version, device) = sync_state::record_tombstone(
            self.db,
            "book",
            &book_id,
            &Version::of(op),
            &op.device_id,
        )?;
        if self.exists("book", &book_id)? {
            self.mark_book_deleted(&book_id, &version, &device)?;
        }
        // Its identifiers go to a live book that links them, if any.
        self.reshow_identifiers_of(&book_id)?;
        Ok(MergeOutcome::Applied)
    }

    /// Hide a book with its winning delete's time and device.
    fn mark_book_deleted(
        &self,
        book_id: &str,
        version: &Version,
        device: &str,
    ) -> Result<(), DbError> {
        self.db.conn.execute(
            "UPDATE books SET deleted_at = ?1, deleted_by_device = ?2 WHERE id = ?3",
            params![version.hlc.physical.to_rfc3339(), device, book_id],
        )?;
        Ok(())
    }

    /// Search matches what the book shows, on every device.
    fn refresh_search_text(&self, book_id: &Uuid) -> Result<(), DbError> {
        crate::BookRepository::new(self.db).update_search_text(book_id)
    }

    /// `updated_at` is local bookkeeping: the latest op time processed for the book.
    fn touch_book(&self, book_id: &str, hlc: &HlcTimestamp) -> Result<(), DbError> {
        self.db.conn.execute(
            "UPDATE books SET updated_at = MAX(updated_at, ?1) WHERE id = ?2",
            params![hlc.physical.to_rfc3339(), book_id],
        )?;
        Ok(())
    }

    fn add_revision(
        &self,
        book_id: &str,
        field: &str,
        op: &SyncOp,
        value: Option<String>,
        bases: &[String],
    ) -> Result<(), DbError> {
        self.db.conn.execute(
            "INSERT OR IGNORE INTO sync_field_revisions
             (entity_type, entity_id, field_name, op_id, hlc, device_id, value)
             VALUES ('book', ?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                book_id,
                field,
                op.op_id.to_string(),
                op.hlc.to_canonical(),
                op.device_id.to_string(),
                value
            ],
        )?;
        for base in bases {
            self.db.conn.execute(
                "INSERT OR IGNORE INTO sync_field_bases
                 (entity_type, entity_id, field_name, op_id, base_op_id)
                 VALUES ('book', ?1, ?2, ?3, ?4)",
                params![book_id, field, op.op_id.to_string(), base],
            )?;
        }
        Ok(())
    }

    /// Every revision of a book field.
    pub(crate) fn revisions(&self, book_id: &str, field: &str) -> Result<Vec<Revision>, DbError> {
        let mut stmt = self.db.conn.prepare(
            "SELECT op_id, hlc, device_id, value FROM sync_field_revisions
             WHERE entity_type = 'book' AND entity_id = ?1 AND field_name = ?2",
        )?;
        let rows = stmt.query_map(params![book_id, field], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (op_id, hlc, device_id, value) = row?;
            if let Some(version) = Version::decode(&format!("{hlc} {op_id}")) {
                out.push(Revision {
                    version,
                    device_id,
                    value,
                });
            }
        }
        Ok(out)
    }

    /// The winning revision of a book field (greatest version).
    pub(crate) fn field_winner(
        &self,
        book_id: &str,
        field: &str,
    ) -> Result<Option<Revision>, DbError> {
        Ok(self
            .revisions(book_id, field)?
            .into_iter()
            .max_by(|a, b| a.version.cmp(&b.version)))
    }

    /// The op ids named as a base by any revision of the field.
    fn bases(&self, book_id: &str, field: &str) -> Result<Vec<String>, DbError> {
        let mut stmt = self.db.conn.prepare(
            "SELECT DISTINCT base_op_id FROM sync_field_bases
             WHERE entity_type = 'book' AND entity_id = ?1 AND field_name = ?2",
        )?;
        let rows = stmt.query_map(params![book_id, field], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Revisions no other revision is based on: the winner and the concurrent writes it beat.
    pub(crate) fn heads(&self, book_id: &str, field: &str) -> Result<Vec<Revision>, DbError> {
        let bases = self.bases(book_id, field)?;
        Ok(self
            .revisions(book_id, field)?
            .into_iter()
            .filter(|r| !bases.contains(&r.version.op_id.to_string()))
            .collect())
    }

    /// Re-derive the review rows of a book field from its revisions: one per head other than
    /// the winner whose value differs from it (`local_*` = the winner, `remote_*` = the other
    /// write). None while a revision names a base that hasn't arrived (the history is
    /// incomplete, so what looks concurrent may not be). Returns the rows added.
    fn refresh_conflicts(&self, book_id: &str, field: &str) -> Result<Vec<MergeConflict>, DbError> {
        let revisions = self.revisions(book_id, field)?;
        let known: Vec<String> = revisions
            .iter()
            .map(|r| r.version.op_id.to_string())
            .collect();
        let bases = self.bases(book_id, field)?;
        let complete = bases.iter().all(|b| known.contains(b));
        let winner = revisions.iter().max_by(|a, b| a.version.cmp(&b.version));
        let losers: Vec<&Revision> = match winner {
            Some(winner) if complete => revisions
                .iter()
                .filter(|r| {
                    r.version != winner.version
                        && !bases.contains(&r.version.op_id.to_string())
                        && r.value != winner.value
                })
                .collect(),
            _ => Vec::new(),
        };

        // Drop rows that are no longer derived. A row whose winner changed is replaced (a new
        // id), so a choice made on what the row showed before can't apply to the new pair.
        let keep: Vec<String> = losers.iter().map(|r| r.version.op_id.to_string()).collect();
        let winner_op = winner.map(|w| w.version.op_id.to_string());
        let mut stmt = self.db.conn.prepare(
            "SELECT id, loser_op_id, winner_op_id FROM sync_conflicts
             WHERE entity_type = 'book' AND entity_id = ?1 AND field_name = ?2 AND resolved = 0",
        )?;
        let existing: Vec<(String, Option<String>, Option<String>)> = stmt
            .query_map(params![book_id, field], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        for (id, loser, winner_id) in &existing {
            if loser.as_ref().is_none_or(|l| !keep.contains(l)) || *winner_id != winner_op {
                self.db
                    .conn
                    .execute("DELETE FROM sync_conflicts WHERE id = ?1", [id])?;
            }
        }
        let Some(winner) = winner.filter(|_| complete) else {
            return Ok(Vec::new());
        };
        let entity_id = Uuid::parse_str(book_id)
            .map_err(|e| DbError::InvalidOperation(format!("bad book id {book_id}: {e}")))?;
        let mut added = Vec::new();
        for loser in losers {
            let inserted = self.db.conn.execute(
                "INSERT OR IGNORE INTO sync_conflicts
                 (id, entity_type, entity_id, field_name, local_value, remote_value,
                  local_hlc, remote_hlc, resolved, created_at, loser_op_id, winner_op_id)
                 VALUES (?1, 'book', ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9, ?10)",
                params![
                    Uuid::now_v7().to_string(),
                    book_id,
                    field,
                    winner.value,
                    loser.value,
                    winner.version.hlc.to_canonical(),
                    loser.version.hlc.to_canonical(),
                    loser.version.hlc.physical.to_rfc3339(),
                    loser.version.op_id.to_string(),
                    winner.version.op_id.to_string(),
                ],
            )?;
            if inserted > 0 {
                added.push(MergeConflict {
                    entity_type: EntityType::Book,
                    entity_id,
                    field_name: field.to_string(),
                    local_value: winner.value.clone(),
                    remote_value: loser.value.clone(),
                    local_hlc: winner.version.hlc.to_canonical(),
                    remote_hlc: loser.version.hlc.to_canonical(),
                });
            }
        }
        Ok(added)
    }

    // -----------------------------------------------------------------------
    // Session — created once; finish fields are registers; never deleted
    // -----------------------------------------------------------------------

    fn merge_session(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        match op.op_type {
            OpType::Create => self.merge_session_create(op),
            OpType::Update => self.merge_session_update(op),
            OpType::Delete => Ok(MergeOutcome::Skipped {
                reason: "sessions are never deleted",
            }),
        }
    }

    fn merge_session_create(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let session_id = op.entity_id.to_string();
        let Some(obj) = Self::fields(op) else {
            return Ok(MergeOutcome::Rejected {
                reason: "session create op missing fields".to_string(),
            });
        };
        if self.exists("session", &session_id)? {
            return self.write_session_fields(op, obj);
        }
        let book_id = obj
            .get("book_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("session missing book_id".to_string()))?;
        if !self.exists("book", book_id)? {
            return Ok(Self::deferred("book", book_id));
        }
        let started_at = obj
            .get("started_at")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("session missing started_at".to_string()))?;
        // An unknown start travels as the finish instant plus this flag (ADR-018).
        let start_unknown = obj
            .get("start_unknown")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let started_at = (!start_unknown).then_some(started_at);
        let created_at = obj
            .get("created_at")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| op.created_at.to_rfc3339());
        self.db.conn.execute(
            "INSERT INTO reading_sessions
             (id, book_id, started_at, finished_at, start_page, end_page, rating, notes, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                session_id,
                book_id,
                started_at,
                obj.get("finished_at").and_then(|v| v.as_str()),
                obj.get("start_page").and_then(|v| v.as_i64()),
                obj.get("end_page").and_then(|v| v.as_i64()),
                obj.get("rating").and_then(|v| v.as_i64()),
                obj.get("notes").and_then(|v| v.as_str()),
                created_at,
            ],
        )?;
        let version = Version::of(op);
        for field in SESSION_FIELDS {
            if obj.contains_key(*field) {
                sync_state::advance_register(
                    self.db,
                    "session",
                    &session_id,
                    field,
                    &version,
                    &op.device_id,
                )?;
            }
        }
        Ok(MergeOutcome::Applied)
    }

    fn merge_session_update(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let session_id = op.entity_id.to_string();
        if !self.exists("session", &session_id)? {
            return Ok(Self::deferred("session", &session_id));
        }
        match Self::fields(op) {
            Some(obj) => self.write_session_fields(op, obj),
            None => Ok(MergeOutcome::Skipped {
                reason: "update op has no fields",
            }),
        }
    }

    /// Write each changeable session field the op is the newest writer of.
    fn write_session_fields(
        &self,
        op: &SyncOp,
        obj: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<MergeOutcome, DbError> {
        let session_id = op.entity_id.to_string();
        let version = Version::of(op);
        let mut applied = false;
        for field in SESSION_FIELDS {
            let Some(value) = obj.get(*field) else {
                continue;
            };
            if sync_state::advance_register(
                self.db,
                "session",
                &session_id,
                field,
                &version,
                &op.device_id,
            )? {
                // field comes from SESSION_FIELDS.
                self.db.conn.execute(
                    &format!("UPDATE reading_sessions SET {field} = ?1 WHERE id = ?2"),
                    params![value_to_sql(value), session_id],
                )?;
                applied = true;
            }
        }
        Ok(if applied {
            MergeOutcome::Applied
        } else {
            MergeOutcome::Skipped {
                reason: "a newer write holds these fields",
            }
        })
    }

    // -----------------------------------------------------------------------
    // Progress — a log of entries; the reading link is a register; deletes win
    // -----------------------------------------------------------------------

    fn merge_progress(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let progress_id = op.entity_id.to_string();
        if op.op_type == OpType::Delete {
            return self.merge_progress_delete(op);
        }
        if sync_state::tombstone(self.db, "progress", &progress_id)?.is_some() {
            return Ok(MergeOutcome::Skipped {
                reason: "progress entry was deleted",
            });
        }
        match op.op_type {
            OpType::Create => self.merge_progress_create(op),
            _ => self.merge_progress_update(op),
        }
    }

    fn merge_progress_create(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let progress_id = op.entity_id.to_string();
        let Some(obj) = Self::fields(op) else {
            return Ok(MergeOutcome::Rejected {
                reason: "progress create op missing fields".to_string(),
            });
        };
        if self.exists("progress", &progress_id)? {
            return self.write_progress_link(op, obj);
        }
        let book_id = obj
            .get("book_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("progress missing book_id".to_string()))?;
        if !self.exists("book", book_id)? {
            return Ok(Self::deferred("book", book_id));
        }
        let session_id = obj.get("session_id").and_then(|v| v.as_str());
        if let Some(session_id) = session_id
            && !self.exists("session", session_id)?
        {
            return Ok(Self::deferred("session", session_id));
        }
        let value = obj
            .get("value")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| DbError::InvalidOperation("progress missing value".to_string()))?;
        let logged_at = obj
            .get("logged_at")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("progress missing logged_at".to_string()))?;
        let created_at = obj
            .get("created_at")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| op.created_at.to_rfc3339());
        self.db.conn.execute(
            "INSERT INTO reading_progress
             (id, book_id, session_id, progress_type, value, note, logged_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                progress_id,
                book_id,
                session_id,
                obj.get("progress_type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("page"),
                value,
                obj.get("note").and_then(|v| v.as_str()),
                logged_at,
                created_at,
            ],
        )?;
        sync_state::advance_register(
            self.db,
            "progress",
            &progress_id,
            "session_id",
            &Version::of(op),
            &op.device_id,
        )?;
        Ok(MergeOutcome::Applied)
    }

    /// An entry relinked to the reading it belongs to.
    fn merge_progress_update(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let progress_id = op.entity_id.to_string();
        if !self.exists("progress", &progress_id)? {
            return Ok(Self::deferred("progress", &progress_id));
        }
        match Self::fields(op) {
            Some(obj) if obj.contains_key("session_id") => self.write_progress_link(op, obj),
            _ => Ok(MergeOutcome::Skipped {
                reason: "progress update has no session_id",
            }),
        }
    }

    fn write_progress_link(
        &self,
        op: &SyncOp,
        obj: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<MergeOutcome, DbError> {
        let progress_id = op.entity_id.to_string();
        let session_id = obj.get("session_id").and_then(|v| v.as_str());
        if let Some(session_id) = session_id
            && !self.exists("session", session_id)?
        {
            return Ok(Self::deferred("session", session_id));
        }
        if sync_state::advance_register(
            self.db,
            "progress",
            &progress_id,
            "session_id",
            &Version::of(op),
            &op.device_id,
        )? {
            self.db.conn.execute(
                "UPDATE reading_progress SET session_id = ?1 WHERE id = ?2",
                params![session_id, progress_id],
            )?;
            return Ok(MergeOutcome::Applied);
        }
        Ok(MergeOutcome::Skipped {
            reason: "a newer write holds the reading link",
        })
    }

    /// A deleted entry is gone for good: the row, its registers, and any op still waiting to
    /// change it.
    fn merge_progress_delete(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let progress_id = op.entity_id.to_string();
        sync_state::record_tombstone(
            self.db,
            "progress",
            &progress_id,
            &Version::of(op),
            &op.device_id,
        )?;
        self.db
            .conn
            .execute("DELETE FROM reading_progress WHERE id = ?1", [&progress_id])?;
        sync_state::clear_registers(self.db, "progress", &progress_id)?;
        self.db.conn.execute(
            "UPDATE sync_ops SET waiting_for = NULL, applied_at = ?1
             WHERE entity_type = 'progress' AND entity_id = ?2 AND waiting_for IS NOT NULL",
            params![chrono::Utc::now().to_rfc3339(), progress_id],
        )?;
        Ok(MergeOutcome::Applied)
    }

    // -----------------------------------------------------------------------
    // Tag — membership and spelling are registers
    // -----------------------------------------------------------------------

    fn merge_tag(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        if op.op_type == OpType::Update {
            return Ok(MergeOutcome::Skipped {
                reason: "tag update not supported",
            });
        }
        let book_id = op.entity_id.to_string();
        let Some(obj) = Self::fields(op) else {
            return Ok(MergeOutcome::Rejected {
                reason: "tag op missing fields".to_string(),
            });
        };
        let tag_name = obj
            .get("tag_name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("tag op missing tag_name".to_string()))?;
        let tag_type = obj
            .get("tag_type")
            .and_then(|v| v.as_str())
            .unwrap_or("general");
        if !self.exists("book", &book_id)? {
            return Ok(Self::deferred("book", &book_id));
        }
        let version = Version::of(op);
        let key = tag_key(tag_type, tag_name);
        // Only an add names the tag; a removal neither creates it nor changes its spelling.
        let tag_id = match op.op_type {
            OpType::Create => Some(self.ensure_tag(tag_name, tag_type, &key, &version, op)?),
            _ => None,
        };

        if !sync_state::advance_register(
            self.db,
            "book_tag",
            &book_id,
            &key,
            &version,
            &op.device_id,
        )? {
            return Ok(MergeOutcome::Skipped {
                reason: "a newer write holds this tag",
            });
        }
        if let Some(tag_id) = tag_id {
            self.db.conn.execute(
                "INSERT OR IGNORE INTO book_tags (book_id, tag_id) VALUES (?1, ?2)",
                params![book_id, tag_id],
            )?;
        } else {
            self.db.conn.execute(
                "DELETE FROM book_tags WHERE book_id = ?1 AND tag_id IN
                 (SELECT id FROM tags WHERE name = ?2 COLLATE NOCASE AND tag_type = ?3)",
                params![book_id, tag_name, tag_type],
            )?;
        }
        Ok(MergeOutcome::Applied)
    }

    /// The tag's row, created if missing. Every add is a spelling candidate (the newest one's
    /// spelling is shown); the tag dates from the earliest add, on every device (a tag the user
    /// just created here takes its add's time).
    fn ensure_tag(
        &self,
        name: &str,
        tag_type: &str,
        key: &str,
        version: &Version,
        op: &SyncOp,
    ) -> Result<String, DbError> {
        let op_time = op.hlc.physical.to_rfc3339();
        let existing: Option<String> = self
            .db
            .conn
            .query_row(
                "SELECT id FROM tags WHERE name = ?1 COLLATE NOCASE AND tag_type = ?2",
                params![name, tag_type],
                |row| row.get(0),
            )
            .optional()?;
        let first_add = sync_state::register(self.db, "tag", key, "name")?.is_none();
        let tag_id = match existing {
            Some(id) => {
                let sql = if first_add {
                    "UPDATE tags SET created_at = ?1 WHERE id = ?2"
                } else {
                    "UPDATE tags SET created_at = MIN(created_at, ?1) WHERE id = ?2"
                };
                self.db.conn.execute(sql, params![op_time, id])?;
                id
            }
            None => {
                let id = Uuid::now_v7().to_string();
                self.db.conn.execute(
                    "INSERT INTO tags (id, name, tag_type, created_at) VALUES (?1, ?2, ?3, ?4)",
                    params![id, name, tag_type, op_time],
                )?;
                id
            }
        };
        if sync_state::advance_register(self.db, "tag", key, "name", version, &op.device_id)? {
            self.db.conn.execute(
                "UPDATE tags SET name = ?1 WHERE id = ?2",
                params![name, tag_id],
            )?;
        }
        Ok(tag_id)
    }

    // -----------------------------------------------------------------------
    // Note — LWW with conflict detection
    // -----------------------------------------------------------------------

    fn merge_note(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        match op.op_type {
            OpType::Create => self.merge_note_create(op),
            OpType::Update => self.merge_note_update(op),
            OpType::Delete => self.merge_note_delete(op),
        }
    }

    fn merge_note_create(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let note_id = op.entity_id.to_string();

        let exists: bool = self.db.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM notes WHERE id = ?1)",
            params![note_id],
            |row| row.get(0),
        )?;
        if exists {
            return self.merge_note_update(op);
        }

        let fields = match &op.fields {
            Some(v) if v.is_object() => v,
            _ => {
                return Ok(MergeOutcome::Rejected {
                    reason: "note create op missing fields".to_string(),
                });
            }
        };
        let obj = fields.as_object().unwrap();

        let book_id = obj
            .get("book_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("note missing book_id".to_string()))?;
        if !self.exists("book", book_id)? {
            return Ok(Self::deferred("book", book_id));
        }
        let content = obj.get("content").and_then(|v| v.as_str()).unwrap_or("");
        let now = op.created_at.to_rfc3339();

        self.db.conn.execute(
            "INSERT INTO notes (id, book_id, content, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![note_id, book_id, content, now, now],
        )?;

        Ok(MergeOutcome::Applied)
    }

    fn merge_note_update(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let note_id = op.entity_id.to_string();
        let hlc_str = op.hlc.to_canonical();
        let device_id = op.device_id.to_string();

        // Check note exists and is not deleted
        let row: Option<(String, bool)> = self
            .db
            .conn
            .query_row(
                "SELECT content, deleted_at IS NOT NULL FROM notes WHERE id = ?1",
                params![note_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        let Some((local_content, deleted)) = row else {
            return Ok(Self::deferred("note", &note_id));
        };
        if deleted {
            return Ok(MergeOutcome::Skipped {
                reason: "note is deleted",
            });
        }

        let fields = match &op.fields {
            Some(v) if v.is_object() => v,
            _ => {
                return Ok(MergeOutcome::Skipped {
                    reason: "update op has no fields",
                });
            }
        };
        let obj = fields.as_object().unwrap();
        let new_content = obj.get("content").and_then(|v| v.as_str()).unwrap_or("");

        let (local_hlc, local_device) = self.get_entity_hlc("note", &note_id, "content")?;

        // Determine if this is a genuine conflict (different device edited)
        let is_conflict = local_hlc.is_some()
            && local_device.as_deref() != Some(&device_id)
            && local_content != new_content;

        if let Some(ref lh) = local_hlc
            && hlc_str <= *lh
        {
            // Incoming is older — skip but store conflict if genuine
            if is_conflict {
                let conflict = self.store_conflict(
                    &op.entity_type,
                    &op.entity_id,
                    "content",
                    Some(&local_content),
                    Some(new_content),
                    lh,
                    &hlc_str,
                )?;
                return Ok(MergeOutcome::SkippedWithConflicts(vec![conflict]));
            }
            return Ok(MergeOutcome::Skipped {
                reason: "note content is up to date",
            });
        }

        let now = chrono::Utc::now().to_rfc3339();
        self.db.conn.execute(
            "UPDATE notes SET content = ?1, updated_at = ?2 WHERE id = ?3",
            params![new_content, now, note_id],
        )?;
        self.upsert_entity_hlc("note", &note_id, "content", &hlc_str, &device_id)?;

        if is_conflict {
            let conflict = self.store_conflict(
                &op.entity_type,
                &op.entity_id,
                "content",
                Some(&local_content),
                Some(new_content),
                local_hlc.as_deref().unwrap_or(""),
                &hlc_str,
            )?;
            return Ok(MergeOutcome::AppliedWithConflicts(vec![conflict]));
        }

        Ok(MergeOutcome::Applied)
    }

    fn merge_note_delete(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let note_id = op.entity_id.to_string();
        let hlc_str = op.hlc.to_canonical();
        let device_id = op.device_id.to_string();

        let count = self.db.conn.execute(
            "UPDATE notes SET deleted_at = ?1, deleted_by_device = ?2
             WHERE id = ?3 AND deleted_at IS NULL",
            params![hlc_str, device_id, note_id],
        )?;

        if count > 0 {
            Ok(MergeOutcome::Applied)
        } else {
            Ok(MergeOutcome::Skipped {
                reason: "note not found or already deleted",
            })
        }
    }

    // -----------------------------------------------------------------------
    // Review — LWW per field with conflict detection
    // -----------------------------------------------------------------------

    fn merge_review(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        match op.op_type {
            OpType::Create => self.merge_review_create(op),
            OpType::Update => self.merge_review_update(op),
            OpType::Delete => self.merge_review_delete(op),
        }
    }

    fn merge_review_create(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let review_id = op.entity_id.to_string();

        let exists: bool = self.db.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM reviews WHERE id = ?1)",
            params![review_id],
            |row| row.get(0),
        )?;
        if exists {
            return self.merge_review_update(op);
        }

        let fields = match &op.fields {
            Some(v) if v.is_object() => v,
            _ => {
                return Ok(MergeOutcome::Rejected {
                    reason: "review create op missing fields".to_string(),
                });
            }
        };
        let obj = fields.as_object().unwrap();

        let book_id = obj
            .get("book_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("review missing book_id".to_string()))?;
        if !self.exists("book", book_id)? {
            return Ok(Self::deferred("book", book_id));
        }
        let content = obj.get("content").and_then(|v| v.as_str());
        let rating = obj.get("rating").and_then(|v| v.as_i64());
        let now = op.created_at.to_rfc3339();

        self.db.conn.execute(
            "INSERT INTO reviews (id, book_id, content, rating, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![review_id, book_id, content, rating, now, now],
        )?;

        Ok(MergeOutcome::Applied)
    }

    fn merge_review_update(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let review_id = op.entity_id.to_string();
        let hlc_str = op.hlc.to_canonical();
        let device_id = op.device_id.to_string();

        // Check review exists and is not deleted
        let row: Option<(Option<String>, Option<i64>, bool)> = self
            .db
            .conn
            .query_row(
                "SELECT content, rating, deleted_at IS NOT NULL FROM reviews WHERE id = ?1",
                params![review_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;

        let Some((local_content, local_rating, deleted)) = row else {
            return Ok(Self::deferred("review", &review_id));
        };
        if deleted {
            return Ok(MergeOutcome::Skipped {
                reason: "review is deleted",
            });
        }

        let fields = match &op.fields {
            Some(v) if v.is_object() => v,
            _ => {
                return Ok(MergeOutcome::Skipped {
                    reason: "update op has no fields",
                });
            }
        };
        let obj = fields.as_object().unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let mut applied_any = false;
        let mut conflicts = Vec::new();

        // Field: content
        if let Some(new_content_val) = obj.get("content") {
            let new_content = new_content_val.as_str();
            let (lh, ld) = self.get_entity_hlc("review", &review_id, "content")?;

            let is_conflict = lh.is_some()
                && ld.as_deref() != Some(&device_id)
                && local_content.as_deref() != new_content;

            let should_apply = match &lh {
                Some(lh) => hlc_str > *lh,
                None => true,
            };

            if should_apply {
                self.db.conn.execute(
                    "UPDATE reviews SET content = ?1, updated_at = ?2 WHERE id = ?3",
                    params![new_content, now, review_id],
                )?;
                self.upsert_entity_hlc("review", &review_id, "content", &hlc_str, &device_id)?;
                applied_any = true;

                if is_conflict {
                    conflicts.push(self.store_conflict(
                        &op.entity_type,
                        &op.entity_id,
                        "content",
                        local_content.as_deref(),
                        new_content,
                        lh.as_deref().unwrap_or(""),
                        &hlc_str,
                    )?);
                }
            } else if is_conflict {
                conflicts.push(self.store_conflict(
                    &op.entity_type,
                    &op.entity_id,
                    "content",
                    local_content.as_deref(),
                    new_content,
                    lh.as_deref().unwrap_or(""),
                    &hlc_str,
                )?);
            }
        }

        // Field: rating
        if let Some(new_rating_val) = obj.get("rating") {
            let new_rating = new_rating_val.as_i64();
            let (lh, ld) = self.get_entity_hlc("review", &review_id, "rating")?;

            let local_rating_str = local_rating.map(|r| r.to_string());
            let new_rating_str = new_rating.map(|r| r.to_string());
            let is_conflict = lh.is_some()
                && ld.as_deref() != Some(&device_id)
                && local_rating_str != new_rating_str;

            let should_apply = match &lh {
                Some(lh) => hlc_str > *lh,
                None => true,
            };

            if should_apply {
                self.db.conn.execute(
                    "UPDATE reviews SET rating = ?1, updated_at = ?2 WHERE id = ?3",
                    params![new_rating, now, review_id],
                )?;
                self.upsert_entity_hlc("review", &review_id, "rating", &hlc_str, &device_id)?;
                applied_any = true;

                if is_conflict {
                    conflicts.push(self.store_conflict(
                        &op.entity_type,
                        &op.entity_id,
                        "rating",
                        local_rating_str.as_deref(),
                        new_rating_str.as_deref(),
                        lh.as_deref().unwrap_or(""),
                        &hlc_str,
                    )?);
                }
            } else if is_conflict {
                conflicts.push(self.store_conflict(
                    &op.entity_type,
                    &op.entity_id,
                    "rating",
                    local_rating_str.as_deref(),
                    new_rating_str.as_deref(),
                    lh.as_deref().unwrap_or(""),
                    &hlc_str,
                )?);
            }
        }

        if !conflicts.is_empty() {
            if applied_any {
                return Ok(MergeOutcome::AppliedWithConflicts(conflicts));
            } else {
                return Ok(MergeOutcome::SkippedWithConflicts(conflicts));
            }
        }
        if applied_any {
            Ok(MergeOutcome::Applied)
        } else {
            Ok(MergeOutcome::Skipped {
                reason: "all review fields are up to date",
            })
        }
    }

    fn merge_review_delete(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let review_id = op.entity_id.to_string();
        let hlc_str = op.hlc.to_canonical();
        let device_id = op.device_id.to_string();

        let count = self.db.conn.execute(
            "UPDATE reviews SET deleted_at = ?1, deleted_by_device = ?2
             WHERE id = ?3 AND deleted_at IS NULL",
            params![hlc_str, device_id, review_id],
        )?;

        if count > 0 {
            Ok(MergeOutcome::Applied)
        } else {
            Ok(MergeOutcome::Skipped {
                reason: "review not found or already deleted",
            })
        }
    }

    // -----------------------------------------------------------------------
    // Setting — LWW per key
    // -----------------------------------------------------------------------

    fn merge_setting(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        match op.op_type {
            OpType::Create => self.merge_setting_upsert(op),
            OpType::Update => self.merge_setting_upsert(op),
            OpType::Delete => self.merge_setting_delete(op),
        }
    }

    fn merge_setting_upsert(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let setting_id = op.entity_id.to_string();
        let hlc_str = op.hlc.to_canonical();

        let fields = match &op.fields {
            Some(v) if v.is_object() => v,
            _ => {
                return Ok(MergeOutcome::Rejected {
                    reason: "setting op missing fields".to_string(),
                });
            }
        };
        let obj = fields.as_object().unwrap();

        let key = obj
            .get("key")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("setting missing key".to_string()))?;
        let value = obj
            .get("value")
            .and_then(|v| v.as_str())
            .ok_or_else(|| DbError::InvalidOperation("setting missing value".to_string()))?;

        // Check if setting exists and compare HLC
        let existing: Option<(String, Option<String>)> = self
            .db
            .conn
            .query_row(
                "SELECT value, sync_hlc FROM user_settings WHERE id = ?1",
                params![setting_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        if let Some((_, Some(ref lh))) = existing
            && hlc_str <= *lh
        {
            return Ok(MergeOutcome::Skipped {
                reason: "setting is up to date",
            });
        }

        let now = chrono::Utc::now().to_rfc3339();
        self.db.conn.execute(
            "INSERT INTO user_settings (id, key, value, sync_hlc, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET value = ?3, sync_hlc = ?4, updated_at = ?5
             WHERE sync_hlc IS NULL OR sync_hlc < ?4",
            params![setting_id, key, value, hlc_str, now],
        )?;

        Ok(MergeOutcome::Applied)
    }

    fn merge_setting_delete(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let setting_id = op.entity_id.to_string();

        let count = self.db.conn.execute(
            "DELETE FROM user_settings WHERE id = ?1",
            params![setting_id],
        )?;

        if count > 0 {
            Ok(MergeOutcome::Applied)
        } else {
            Ok(MergeOutcome::Skipped {
                reason: "setting not found",
            })
        }
    }

    // -----------------------------------------------------------------------
    // Helpers
    // -----------------------------------------------------------------------

    /// Upsert a provenance record with the sync HLC.
    fn upsert_provenance(&self, book_id: &str, field_name: &str, hlc: &str) -> Result<(), DbError> {
        self.db.conn.execute(
            "INSERT INTO metadata_provenance (book_id, field_name, source, source_date, is_user_override, sync_hlc)
             VALUES (?1, ?2, 'sync', ?3, 0, ?3)
             ON CONFLICT (book_id, field_name) DO UPDATE SET sync_hlc = ?3
             WHERE sync_hlc IS NULL OR sync_hlc < ?3",
            params![book_id, field_name, hlc],
        )?;
        Ok(())
    }

    /// Upsert an entity-level HLC record for non-book entities.
    fn upsert_entity_hlc(
        &self,
        entity_type: &str,
        entity_id: &str,
        field_name: &str,
        hlc: &str,
        device_id: &str,
    ) -> Result<(), DbError> {
        self.db.conn.execute(
            "INSERT INTO sync_entity_hlc (entity_type, entity_id, field_name, sync_hlc, device_id)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (entity_type, entity_id, field_name) DO UPDATE
             SET sync_hlc = ?4, device_id = ?5
             WHERE sync_hlc < ?4",
            params![entity_type, entity_id, field_name, hlc, device_id],
        )?;
        Ok(())
    }

    /// Get the current HLC and device for an entity field.
    fn get_entity_hlc(
        &self,
        entity_type: &str,
        entity_id: &str,
        field_name: &str,
    ) -> Result<(Option<String>, Option<String>), DbError> {
        let result: Option<(String, Option<String>)> = self
            .db
            .conn
            .query_row(
                "SELECT sync_hlc, device_id FROM sync_entity_hlc
                 WHERE entity_type = ?1 AND entity_id = ?2 AND field_name = ?3",
                params![entity_type, entity_id, field_name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;

        match result {
            Some((hlc, device)) => Ok((Some(hlc), device)),
            None => Ok((None, None)),
        }
    }

    /// Store a conflict in the sync_conflicts table for user review.
    #[allow(clippy::too_many_arguments)]
    fn store_conflict(
        &self,
        entity_type: &EntityType,
        entity_id: &Uuid,
        field_name: &str,
        local_value: Option<&str>,
        remote_value: Option<&str>,
        local_hlc: &str,
        remote_hlc: &str,
    ) -> Result<MergeConflict, DbError> {
        let conflict_id = Uuid::now_v7().to_string();
        let now = chrono::Utc::now().to_rfc3339();

        self.db.conn.execute(
            "INSERT OR IGNORE INTO sync_conflicts
             (id, entity_type, entity_id, field_name, local_value, remote_value,
              local_hlc, remote_hlc, resolved, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9)",
            params![
                conflict_id,
                entity_type.as_str(),
                entity_id.to_string(),
                field_name,
                local_value,
                remote_value,
                local_hlc,
                remote_hlc,
                now,
            ],
        )?;

        Ok(MergeConflict {
            entity_type: *entity_type,
            entity_id: *entity_id,
            field_name: field_name.to_string(),
            local_value: local_value.map(|s| s.to_string()),
            remote_value: remote_value.map(|s| s.to_string()),
            local_hlc: local_hlc.to_string(),
            remote_hlc: remote_hlc.to_string(),
        })
    }
}

/// Convert a serde_json::Value to a string suitable for SQL binding.
fn value_to_sql(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(if *b { "1" } else { "0" }.to_string()),
        other => Some(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toku_core::sync::{HlcTimestamp, HybridClock, SyncOp};

    fn setup_db() -> Database {
        Database::open_in_memory().expect("in-memory DB")
    }

    fn make_clock(device_id: &uuid::Uuid) -> HybridClock {
        HybridClock::new(device_id)
    }

    fn make_book_create(
        device_id: uuid::Uuid,
        hlc: HlcTimestamp,
        book_id: uuid::Uuid,
        title: &str,
    ) -> SyncOp {
        SyncOp::new(
            device_id,
            hlc,
            EntityType::Book,
            book_id,
            OpType::Create,
            Some(serde_json::json!({
                "title": title,
                "status": "want-to-read",
                "format": "physical",
            })),
        )
    }

    fn make_book_update(
        device_id: uuid::Uuid,
        hlc: HlcTimestamp,
        book_id: uuid::Uuid,
        fields: serde_json::Value,
    ) -> SyncOp {
        SyncOp::new(
            device_id,
            hlc,
            EntityType::Book,
            book_id,
            OpType::Update,
            Some(fields),
        )
    }

    // -------------------------------------------------------------------
    // Book — field-level merge
    // -------------------------------------------------------------------

    #[test]
    fn book_create_inserts_new_book() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let op = make_book_create(dev_a, clock.now(), book_id, "Dune");
        let result = engine.apply_op(&op).unwrap();
        assert!(result.was_applied());

        let title: String = db
            .conn
            .query_row(
                "SELECT title FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "Dune");
    }

    /// The ops a lossless Goodreads import emits (#293, ADR-018) apply here, and also satisfy what
    /// the previous build requires: it skips book fields outside its whitelist, and it rejects a
    /// session create without a string `started_at` (which would retry on every sync).
    #[test]
    fn previous_build_applies_new_ops() {
        const PREVIOUS_BOOK_FIELDS: &[&str] = &[
            "title",
            "subtitle",
            "description",
            "page_count",
            "pub_date",
            "language",
            "format",
            "duration_minutes",
            "cover_hash",
            "work_id",
            "status",
            "rating",
        ];
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);

        let mut book = toku_core::Book::new("Dune");
        book.publisher = Some("Ace".to_string());
        book.read_count = Some(2);
        let create = crate::repo::book_op_fields(&book);
        assert!(
            create["title"].is_string(),
            "the previous build needs the known fields"
        );
        let op = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Book,
            book.id,
            OpType::Create,
            Some(create),
        );
        assert!(engine.apply_op(&op).unwrap().was_applied());

        let update = serde_json::json!({
            "publisher": "Ace Books",
            "read_count": 3,
            "created_at": "2022-06-15T12:00:00+00:00",
        });
        let unknown_to_previous: Vec<&str> = update
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .filter(|k| !PREVIOUS_BOOK_FIELDS.contains(k))
            .collect();
        assert_eq!(
            unknown_to_previous,
            ["created_at", "publisher", "read_count"]
        );
        let op = make_book_update(dev_a, clock.now(), book.id, update);
        assert!(engine.apply_op(&op).unwrap().was_applied());
        let (publisher, read_count, created_at): (String, i64, String) = db
            .conn
            .query_row(
                "SELECT publisher, read_count, created_at FROM books WHERE id = ?1",
                params![book.id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((publisher.as_str(), read_count), ("Ace Books", 3));
        assert_eq!(created_at, "2022-06-15T12:00:00+00:00");

        let finished = chrono::DateTime::parse_from_rfc3339("2024-03-15T12:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let mut session = toku_core::ReadingSession::new(book.id);
        session.started_at = None;
        session.finished_at = Some(finished);
        session.created_at = finished;
        let fields = crate::repo::session_op_fields(&session);
        assert_eq!(
            fields["started_at"].as_str(),
            Some(finished.to_rfc3339().as_str())
        );
        assert_eq!(fields["start_unknown"], serde_json::Value::Bool(true));
        let op = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Session,
            session.id,
            OpType::Create,
            Some(fields),
        );
        assert!(engine.apply_op(&op).unwrap().was_applied());
        let (started, fin): (Option<String>, String) = db
            .conn
            .query_row(
                "SELECT started_at, finished_at FROM reading_sessions WHERE id = ?1",
                params![session.id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(
            started, None,
            "this build stores the unknown start as unknown"
        );
        assert_eq!(fin, finished.to_rfc3339());

        // A session whose start is known carries no flag.
        let known = crate::repo::session_op_fields(&toku_core::ReadingSession::new(book.id));
        assert!(known.get("start_unknown").is_none());
    }

    /// Devices no longer send `cover_hash` (ADR-017 D-08), but an op from an older device that
    /// carries one still merges.
    #[test]
    fn a_legacy_cover_hash_in_a_book_create_still_merges() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let op = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Book,
            book_id,
            OpType::Create,
            Some(serde_json::json!({
                "title": "Old", "status": "want-to-read", "format": "physical",
                "cover_hash": "abc123",
            })),
        );
        assert!(engine.apply_op(&op).unwrap().was_applied());
        let hash: Option<String> = db
            .conn
            .query_row(
                "SELECT cover_hash FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hash.as_deref(), Some("abc123"));
    }

    #[test]
    fn book_different_fields_no_conflict() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let mut clock_b = make_clock(&dev_b);
        let book_id = Uuid::now_v7();

        // Create book
        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Device A updates title
        let op_a = make_book_update(
            dev_a,
            clock_a.now(),
            book_id,
            serde_json::json!({"title": "Dune (Revised)"}),
        );
        engine.apply_op(&op_a).unwrap();

        // Device B updates rating
        let op_b = make_book_update(
            dev_b,
            clock_b.now(),
            book_id,
            serde_json::json!({"rating": 9}),
        );
        let result = engine.apply_op(&op_b).unwrap();
        assert!(result.was_applied());

        // Both fields should be applied
        let (title, rating): (String, Option<i64>) = db
            .conn
            .query_row(
                "SELECT title, rating FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(title, "Dune (Revised)");
        assert_eq!(rating, Some(9));
    }

    #[test]
    fn book_lww_later_hlc_wins() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let book_id = Uuid::now_v7();

        // Create book with deterministic HLC (earliest)
        let hlc_create = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let create = make_book_create(dev_a, hlc_create, book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Device A updates title at T1 (deterministic)
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = make_book_update(
            dev_a,
            hlc_a.clone(),
            book_id,
            serde_json::json!({"title": "Title from A"}),
        );
        engine.apply_op(&op_a).unwrap();

        // Device B updates title at T2 (later — deterministic)
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        assert!(
            hlc_b.to_canonical() > hlc_a.to_canonical(),
            "B's HLC should be later"
        );
        let op_b = make_book_update(
            dev_b,
            hlc_b,
            book_id,
            serde_json::json!({"title": "Title from B"}),
        );
        let result = engine.apply_op(&op_b).unwrap();
        assert!(result.was_applied());

        let title: String = db
            .conn
            .query_row(
                "SELECT title FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "Title from B");
    }

    #[test]
    fn book_lww_older_hlc_skipped() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let book_id = Uuid::now_v7();

        // Create book with deterministic HLC (earliest)
        let hlc_create = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let create = make_book_create(dev_a, hlc_create, book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Device B updates title at T1 (earlier — deterministic)
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = make_book_update(
            dev_b,
            hlc_b,
            book_id,
            serde_json::json!({"title": "Title from B"}),
        );
        engine.apply_op(&op_b).unwrap();

        // Device A updates title at T2 (later — deterministic)
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = make_book_update(
            dev_a,
            hlc_a,
            book_id,
            serde_json::json!({"title": "Title from A"}),
        );
        engine.apply_op(&op_a).unwrap();

        // Now try to apply an old B op — should be skipped
        let old_hlc = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2020-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_old = make_book_update(
            dev_b,
            old_hlc,
            book_id,
            serde_json::json!({"title": "Very old title"}),
        );
        let result = engine.apply_op(&op_old).unwrap();
        assert!(!result.was_applied(), "old HLC should not win: {result:?}");

        let title: String = db
            .conn
            .query_row(
                "SELECT title FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(title, "Title from A");
    }

    #[test]
    fn book_delete_sets_deleted_at() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        // Create book
        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Delete it
        let del_hlc = clock_a.now();
        let del = SyncOp::new(
            dev_a,
            del_hlc.clone(),
            EntityType::Book,
            book_id,
            OpType::Delete,
            None,
        );
        let result = engine.apply_op(&del).unwrap();
        assert!(result.was_applied());

        let deleted_at: Option<String> = db
            .conn
            .query_row(
                "SELECT deleted_at FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert!(deleted_at.is_some());
        assert_eq!(deleted_at.unwrap(), del_hlc.physical.to_rfc3339());
    }

    #[test]
    fn book_update_after_delete_is_skipped() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let del = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Book,
            book_id,
            OpType::Delete,
            None,
        );
        engine.apply_op(&del).unwrap();

        let update = make_book_update(
            dev_a,
            clock_a.now(),
            book_id,
            serde_json::json!({"title": "New"}),
        );
        engine.apply_op(&update).unwrap();
        // Recorded (so every order agrees), but the book stays deleted.
        let (title, deleted): (String, Option<String>) = db
            .conn
            .query_row(
                "SELECT title, deleted_at FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(title, "New");
        assert!(deleted.is_some());
    }

    // -------------------------------------------------------------------
    // Status transitions
    // -------------------------------------------------------------------

    #[test]
    fn status_valid_transition_applies() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // want-to-read → reading (valid)
        let op = make_book_update(
            dev_a,
            clock_a.now(),
            book_id,
            serde_json::json!({"status": "reading"}),
        );
        let result = engine.apply_op(&op).unwrap();
        assert!(result.was_applied());

        let status: String = db
            .conn
            .query_row(
                "SELECT status FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "reading");
    }

    #[test]
    fn status_merges_last_writer_wins_without_a_transition_check() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // want-to-read → read: the sender checked the transition against its own state; the
        // receiver can't judge it (ops arrive in any order), so it merges like any field.
        let op = make_book_update(
            dev_a,
            clock_a.now(),
            book_id,
            serde_json::json!({"status": "read"}),
        );
        let result = engine.apply_op(&op).unwrap();
        assert!(result.was_applied());

        let status: String = db
            .conn
            .query_row(
                "SELECT status FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(status, "read");
    }

    // -------------------------------------------------------------------
    // Session — append-only
    // -------------------------------------------------------------------

    #[test]
    fn session_create_inserts_new() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let session_id = Uuid::now_v7();

        // Create book first
        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let session_op = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Session,
            session_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "started_at": "2026-06-01T10:00:00Z",
                "notes": "Great start",
            })),
        );
        let result = engine.apply_op(&session_op).unwrap();
        assert!(result.was_applied());

        let notes: Option<String> = db
            .conn
            .query_row(
                "SELECT notes FROM reading_sessions WHERE id = ?1",
                params![session_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(notes.as_deref(), Some("Great start"));
    }

    #[test]
    fn session_create_for_an_existing_session_merges_its_fields() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let session_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let session_op = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Session,
            session_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "started_at": "2026-06-01T10:00:00Z",
            })),
        );
        engine.apply_op(&session_op).unwrap();

        // A later create for the same session (e.g. a backfill) merges like an update.
        let dup = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Session,
            session_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "started_at": "2026-06-01T10:00:00Z",
                "notes": "Different notes",
            })),
        );
        engine.apply_op(&dup).unwrap();
        let notes: Option<String> = db
            .conn
            .query_row(
                "SELECT notes FROM reading_sessions WHERE id = ?1",
                params![session_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(notes.as_deref(), Some("Different notes"));
        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM reading_sessions", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn session_update_waits_for_its_session_and_delete_is_skipped() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let session_id = Uuid::now_v7();

        let update = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Session,
            session_id,
            OpType::Update,
            None,
        );
        assert!(matches!(
            engine.apply_op(&update).unwrap(),
            MergeOutcome::Deferred { waiting_for } if waiting_for == format!("session:{session_id}")
        ));

        let delete = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Session,
            session_id,
            OpType::Delete,
            None,
        );
        assert!(matches!(
            engine.apply_op(&delete).unwrap(),
            MergeOutcome::Skipped { .. }
        ));
    }

    // -------------------------------------------------------------------
    // Progress — monotonic
    // -------------------------------------------------------------------

    #[test]
    fn progress_higher_value_applied() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let mut clock_b = make_clock(&dev_b);
        let book_id = Uuid::now_v7();

        // Create book
        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Device A logs page 50
        let prog_a = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Progress,
            Uuid::now_v7(),
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "progress_type": "page",
                "value": 50,
                "logged_at": "2026-06-01T10:00:00Z",
            })),
        );
        let result = engine.apply_op(&prog_a).unwrap();
        assert!(result.was_applied());

        // Device B logs page 100 (higher — should apply)
        let prog_b = SyncOp::new(
            dev_b,
            clock_b.now(),
            EntityType::Progress,
            Uuid::now_v7(),
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "progress_type": "page",
                "value": 100,
                "logged_at": "2026-06-01T12:00:00Z",
            })),
        );
        let result = engine.apply_op(&prog_b).unwrap();
        assert!(result.was_applied());
    }

    #[test]
    fn progress_entries_are_history_whatever_their_value() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let mut clock_b = make_clock(&dev_b);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Log page 100 first
        let prog_high = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Progress,
            Uuid::now_v7(),
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "progress_type": "page",
                "value": 100,
                "logged_at": "2026-06-01T12:00:00Z",
            })),
        );
        engine.apply_op(&prog_high).unwrap();

        // Page 50 logged earlier on another device: progress is a log, so it is kept (the
        // current position is the latest `logged_at`, which every order agrees on).
        let prog_low = SyncOp::new(
            dev_b,
            clock_b.now(),
            EntityType::Progress,
            Uuid::now_v7(),
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "progress_type": "page",
                "value": 50,
                "logged_at": "2026-06-01T10:00:00Z",
            })),
        );
        assert!(engine.apply_op(&prog_low).unwrap().was_applied());

        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM reading_progress WHERE book_id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    // -------------------------------------------------------------------
    // Tag — add/remove
    // -------------------------------------------------------------------

    #[test]
    fn tag_create_adds_to_book() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let tag_op = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Tag,
            book_id,
            OpType::Create,
            Some(serde_json::json!({
                "tag_name": "sci-fi",
                "tag_type": "general",
            })),
        );
        let result = engine.apply_op(&tag_op).unwrap();
        assert!(result.was_applied());

        let tag_count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM book_tags bt
                 JOIN tags t ON bt.tag_id = t.id
                 WHERE bt.book_id = ?1 AND t.name = 'sci-fi'",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tag_count, 1);
    }

    #[test]
    fn tag_delete_removes_from_book() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Add tag
        let add = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Tag,
            book_id,
            OpType::Create,
            Some(serde_json::json!({"tag_name": "sci-fi"})),
        );
        engine.apply_op(&add).unwrap();

        // Remove tag
        let remove = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Tag,
            book_id,
            OpType::Delete,
            Some(serde_json::json!({"tag_name": "sci-fi"})),
        );
        let result = engine.apply_op(&remove).unwrap();
        assert!(result.was_applied());

        let tag_count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM book_tags WHERE book_id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tag_count, 0);
    }

    // -------------------------------------------------------------------
    // Two-device scenarios
    // -------------------------------------------------------------------

    #[test]
    fn two_devices_edit_different_book_fields() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let mut clock_b = make_clock(&dev_b);
        let book_id = Uuid::now_v7();

        // Device A creates book
        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Device A edits description
        let op_a = make_book_update(
            dev_a,
            clock_a.now(),
            book_id,
            serde_json::json!({"description": "A desert planet saga"}),
        );
        engine.apply_op(&op_a).unwrap();

        // Device B edits page_count
        let op_b = make_book_update(
            dev_b,
            clock_b.now(),
            book_id,
            serde_json::json!({"page_count": 896}),
        );
        engine.apply_op(&op_b).unwrap();

        let (desc, pages): (Option<String>, Option<i64>) = db
            .conn
            .query_row(
                "SELECT description, page_count FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(desc.as_deref(), Some("A desert planet saga"));
        assert_eq!(pages, Some(896));
    }

    #[test]
    fn two_devices_same_field_last_write_wins() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Simulate: device A writes rating=7 at T1 (earlier — deterministic)
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = make_book_update(dev_a, hlc_a, book_id, serde_json::json!({"rating": 7}));
        engine.apply_op(&op_a).unwrap();

        // Device B writes rating=9 at T2 (later — deterministic)
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = make_book_update(dev_b, hlc_b, book_id, serde_json::json!({"rating": 9}));
        engine.apply_op(&op_b).unwrap();

        let rating: i64 = db
            .conn
            .query_row(
                "SELECT rating FROM books WHERE id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(rating, 9);
    }

    #[test]
    fn two_devices_session_both_append() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let mut clock_b = make_clock(&dev_b);
        let book_id = Uuid::now_v7();
        let session_a = Uuid::now_v7();
        let session_b = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Device A creates a session
        let sa = SyncOp::new(
            dev_a,
            clock_a.now(),
            EntityType::Session,
            session_a,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "started_at": "2026-06-01T10:00:00Z",
            })),
        );
        engine.apply_op(&sa).unwrap();

        // Device B creates a different session
        let sb = SyncOp::new(
            dev_b,
            clock_b.now(),
            EntityType::Session,
            session_b,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "started_at": "2026-06-02T10:00:00Z",
            })),
        );
        engine.apply_op(&sb).unwrap();

        // Both sessions exist
        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM reading_sessions WHERE book_id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    // -------------------------------------------------------------------
    // Note — LWW with conflict detection
    // -------------------------------------------------------------------

    fn make_note_create(
        device_id: uuid::Uuid,
        hlc: HlcTimestamp,
        note_id: uuid::Uuid,
        book_id: uuid::Uuid,
        content: &str,
    ) -> SyncOp {
        SyncOp::new(
            device_id,
            hlc,
            EntityType::Note,
            note_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "content": content,
            })),
        )
    }

    fn make_note_update(
        device_id: uuid::Uuid,
        hlc: HlcTimestamp,
        note_id: uuid::Uuid,
        content: &str,
    ) -> SyncOp {
        SyncOp::new(
            device_id,
            hlc,
            EntityType::Note,
            note_id,
            OpType::Update,
            Some(serde_json::json!({
                "content": content,
            })),
        )
    }

    #[test]
    fn note_create_inserts_new() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let note_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let op = make_note_create(dev_a, clock.now(), note_id, book_id, "Great book");
        let result = engine.apply_op(&op).unwrap();
        assert!(result.was_applied());
        assert!(!result.has_conflicts());

        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM notes WHERE id = ?1",
                params![note_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "Great book");
    }

    #[test]
    fn note_create_missing_fields_rejected() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);

        let op = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Note,
            Uuid::now_v7(),
            OpType::Create,
            None,
        );
        let result = engine.apply_op(&op).unwrap();
        assert!(matches!(result, MergeOutcome::Rejected { .. }));
    }

    #[test]
    fn note_update_from_same_device_no_conflict() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let note_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let op = make_note_create(dev_a, clock.now(), note_id, book_id, "Draft 1");
        engine.apply_op(&op).unwrap();

        // Same device updates note — no conflict
        let update = make_note_update(dev_a, clock.now(), note_id, "Draft 2");
        let result = engine.apply_op(&update).unwrap();
        assert!(result.was_applied());
        assert!(!result.has_conflicts());

        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM notes WHERE id = ?1",
                params![note_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "Draft 2");
    }

    #[test]
    fn note_two_devices_conflict_detected() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let book_id = Uuid::now_v7();
        let note_id = Uuid::now_v7();

        // Device A creates book and note
        let hlc_create = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let create = make_book_create(dev_a, hlc_create.clone(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let hlc_note = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-02-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let note_create = make_note_create(dev_a, hlc_note, note_id, book_id, "Original");
        engine.apply_op(&note_create).unwrap();

        // Device A updates note at T1
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = make_note_update(dev_a, hlc_a, note_id, "Edit from A");
        engine.apply_op(&op_a).unwrap();

        // Device B updates note at T2 (later) — conflict: both devices edited
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = make_note_update(dev_b, hlc_b, note_id, "Edit from B");
        let result = engine.apply_op(&op_b).unwrap();

        // B's edit wins (newer HLC), but conflict is stored
        assert!(result.was_applied());
        assert!(result.has_conflicts());
        let conflicts = result.conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].field_name, "content");
        assert_eq!(conflicts[0].local_value.as_deref(), Some("Edit from A"));
        assert_eq!(conflicts[0].remote_value.as_deref(), Some("Edit from B"));

        // Note content should be B's edit
        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM notes WHERE id = ?1",
                params![note_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "Edit from B");

        // Conflict should be in sync_conflicts table
        let conflict_count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sync_conflicts
                 WHERE entity_type = 'note' AND entity_id = ?1",
                params![note_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(conflict_count, 1);
    }

    #[test]
    fn note_two_devices_older_edit_skipped_with_conflict() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let book_id = Uuid::now_v7();
        let note_id = Uuid::now_v7();

        // Setup: create book and note
        let hlc_0 = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let create = make_book_create(dev_a, hlc_0.clone(), book_id, "Dune");
        engine.apply_op(&create).unwrap();
        let note_op = make_note_create(dev_a, hlc_0, note_id, book_id, "Original");
        engine.apply_op(&note_op).unwrap();

        // Device A edits at T2 (later)
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = make_note_update(dev_a, hlc_a, note_id, "Latest from A");
        engine.apply_op(&op_a).unwrap();

        // Device B edits at T1 (earlier) — arrives after A's edit
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = make_note_update(dev_b, hlc_b, note_id, "Older from B");
        let result = engine.apply_op(&op_b).unwrap();

        // B's edit is skipped (older HLC), but conflict is stored
        assert!(!result.was_applied());
        assert!(result.has_conflicts());
        assert!(matches!(result, MergeOutcome::SkippedWithConflicts(_)));

        // Note content should still be A's edit
        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM notes WHERE id = ?1",
                params![note_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "Latest from A");
    }

    #[test]
    fn note_delete_sets_tombstone() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let note_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();
        let note = make_note_create(dev_a, clock.now(), note_id, book_id, "A note");
        engine.apply_op(&note).unwrap();

        let del = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Note,
            note_id,
            OpType::Delete,
            None,
        );
        let result = engine.apply_op(&del).unwrap();
        assert!(result.was_applied());

        let deleted: bool = db
            .conn
            .query_row(
                "SELECT deleted_at IS NOT NULL FROM notes WHERE id = ?1",
                params![note_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert!(deleted);
    }

    #[test]
    fn note_update_after_delete_is_skipped() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let note_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();
        let note = make_note_create(dev_a, clock.now(), note_id, book_id, "A note");
        engine.apply_op(&note).unwrap();

        let del = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Note,
            note_id,
            OpType::Delete,
            None,
        );
        engine.apply_op(&del).unwrap();

        let update = make_note_update(dev_a, clock.now(), note_id, "Updated after delete");
        let result = engine.apply_op(&update).unwrap();
        assert!(matches!(result, MergeOutcome::Skipped { reason } if reason == "note is deleted"));
    }

    // -------------------------------------------------------------------
    // Review — LWW per field with conflict detection
    // -------------------------------------------------------------------

    #[test]
    fn review_create_inserts_new() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let review_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let op = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Review,
            review_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "content": "Amazing book",
                "rating": 9,
            })),
        );
        let result = engine.apply_op(&op).unwrap();
        assert!(result.was_applied());

        let (content, rating): (Option<String>, Option<i64>) = db
            .conn
            .query_row(
                "SELECT content, rating FROM reviews WHERE id = ?1",
                params![review_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(content.as_deref(), Some("Amazing book"));
        assert_eq!(rating, Some(9));
    }

    #[test]
    fn review_two_devices_different_fields_no_conflict() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let book_id = Uuid::now_v7();
        let review_id = Uuid::now_v7();

        // Create book and review
        let hlc_0 = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let create = make_book_create(dev_a, hlc_0.clone(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let review_create = SyncOp::new(
            dev_a,
            hlc_0,
            EntityType::Review,
            review_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "content": "Good",
                "rating": 7,
            })),
        );
        engine.apply_op(&review_create).unwrap();

        // Device A edits content
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = SyncOp::new(
            dev_a,
            hlc_a,
            EntityType::Review,
            review_id,
            OpType::Update,
            Some(serde_json::json!({"content": "Updated review text"})),
        );
        engine.apply_op(&op_a).unwrap();

        // Device B edits rating (different field — no conflict)
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = SyncOp::new(
            dev_b,
            hlc_b,
            EntityType::Review,
            review_id,
            OpType::Update,
            Some(serde_json::json!({"rating": 9})),
        );
        let result = engine.apply_op(&op_b).unwrap();
        assert!(result.was_applied());
        assert!(!result.has_conflicts());

        let (content, rating): (Option<String>, Option<i64>) = db
            .conn
            .query_row(
                "SELECT content, rating FROM reviews WHERE id = ?1",
                params![review_id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(content.as_deref(), Some("Updated review text"));
        assert_eq!(rating, Some(9));
    }

    #[test]
    fn review_two_devices_same_field_conflict_detected() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let book_id = Uuid::now_v7();
        let review_id = Uuid::now_v7();

        let hlc_0 = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let create = make_book_create(dev_a, hlc_0.clone(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let review_create = SyncOp::new(
            dev_a,
            hlc_0,
            EntityType::Review,
            review_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "content": "Original",
                "rating": 7,
            })),
        );
        engine.apply_op(&review_create).unwrap();

        // Device A edits content
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = SyncOp::new(
            dev_a,
            hlc_a,
            EntityType::Review,
            review_id,
            OpType::Update,
            Some(serde_json::json!({"content": "Review from A"})),
        );
        engine.apply_op(&op_a).unwrap();

        // Device B also edits content (later HLC — wins, but conflict stored)
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = SyncOp::new(
            dev_b,
            hlc_b,
            EntityType::Review,
            review_id,
            OpType::Update,
            Some(serde_json::json!({"content": "Review from B"})),
        );
        let result = engine.apply_op(&op_b).unwrap();

        assert!(result.was_applied());
        assert!(result.has_conflicts());
        let conflicts = result.conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].field_name, "content");

        let content: String = db
            .conn
            .query_row(
                "SELECT content FROM reviews WHERE id = ?1",
                params![review_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(content, "Review from B");
    }

    #[test]
    fn review_delete_sets_tombstone() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let book_id = Uuid::now_v7();
        let review_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        let review = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Review,
            review_id,
            OpType::Create,
            Some(serde_json::json!({
                "book_id": book_id.to_string(),
                "content": "Great",
            })),
        );
        engine.apply_op(&review).unwrap();

        let del = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Review,
            review_id,
            OpType::Delete,
            None,
        );
        let result = engine.apply_op(&del).unwrap();
        assert!(result.was_applied());

        let deleted: bool = db
            .conn
            .query_row(
                "SELECT deleted_at IS NOT NULL FROM reviews WHERE id = ?1",
                params![review_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert!(deleted);
    }

    // -------------------------------------------------------------------
    // Setting — LWW per key
    // -------------------------------------------------------------------

    #[test]
    fn setting_create_inserts_new() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let setting_id = Uuid::now_v7();

        let op = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Setting,
            setting_id,
            OpType::Create,
            Some(serde_json::json!({
                "key": "theme",
                "value": "dark",
            })),
        );
        let result = engine.apply_op(&op).unwrap();
        assert!(result.was_applied());

        let value: String = db
            .conn
            .query_row(
                "SELECT value FROM user_settings WHERE id = ?1",
                params![setting_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, "dark");
    }

    #[test]
    fn setting_lww_later_wins() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let setting_id = Uuid::now_v7();

        // Device A sets theme=dark at T1
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = SyncOp::new(
            dev_a,
            hlc_a,
            EntityType::Setting,
            setting_id,
            OpType::Create,
            Some(serde_json::json!({"key": "theme", "value": "dark"})),
        );
        engine.apply_op(&op_a).unwrap();

        // Device B sets theme=light at T2 (later — wins)
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = SyncOp::new(
            dev_b,
            hlc_b,
            EntityType::Setting,
            setting_id,
            OpType::Update,
            Some(serde_json::json!({"key": "theme", "value": "light"})),
        );
        let result = engine.apply_op(&op_b).unwrap();
        assert!(result.was_applied());

        let value: String = db
            .conn
            .query_row(
                "SELECT value FROM user_settings WHERE id = ?1",
                params![setting_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, "light");
    }

    #[test]
    fn setting_lww_older_skipped() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let setting_id = Uuid::now_v7();

        // Device A sets theme=dark at T2 (later)
        let hlc_a = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:01Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "aaaaaaaaaaaa",
        );
        let op_a = SyncOp::new(
            dev_a,
            hlc_a,
            EntityType::Setting,
            setting_id,
            OpType::Create,
            Some(serde_json::json!({"key": "theme", "value": "dark"})),
        );
        engine.apply_op(&op_a).unwrap();

        // Device B sets theme=light at T1 (earlier — skipped)
        let hlc_b = HlcTimestamp::new(
            chrono::DateTime::parse_from_rfc3339("2025-06-01T00:00:00Z")
                .unwrap()
                .with_timezone(&chrono::Utc),
            0,
            "bbbbbbbbbbbb",
        );
        let op_b = SyncOp::new(
            dev_b,
            hlc_b,
            EntityType::Setting,
            setting_id,
            OpType::Update,
            Some(serde_json::json!({"key": "theme", "value": "light"})),
        );
        let result = engine.apply_op(&op_b).unwrap();
        assert!(matches!(result, MergeOutcome::Skipped { .. }));

        let value: String = db
            .conn
            .query_row(
                "SELECT value FROM user_settings WHERE id = ?1",
                params![setting_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(value, "dark");
    }

    #[test]
    fn setting_delete_removes() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);
        let setting_id = Uuid::now_v7();

        let create = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Setting,
            setting_id,
            OpType::Create,
            Some(serde_json::json!({"key": "theme", "value": "dark"})),
        );
        engine.apply_op(&create).unwrap();

        let del = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Setting,
            setting_id,
            OpType::Delete,
            None,
        );
        let result = engine.apply_op(&del).unwrap();
        assert!(result.was_applied());

        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM user_settings WHERE id = ?1",
                params![setting_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn setting_missing_fields_rejected() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock = make_clock(&dev_a);

        let op = SyncOp::new(
            dev_a,
            clock.now(),
            EntityType::Setting,
            Uuid::now_v7(),
            OpType::Create,
            None,
        );
        let result = engine.apply_op(&op).unwrap();
        assert!(matches!(result, MergeOutcome::Rejected { .. }));
    }

    // -------------------------------------------------------------------
    // Two-device note scenarios
    // -------------------------------------------------------------------

    #[test]
    fn two_devices_edit_different_notes_no_conflict() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let dev_b = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let mut clock_b = make_clock(&dev_b);
        let book_id = Uuid::now_v7();
        let note_a = Uuid::now_v7();
        let note_b = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");
        engine.apply_op(&create).unwrap();

        // Device A creates note A
        let op_a = make_note_create(dev_a, clock_a.now(), note_a, book_id, "Note A");
        engine.apply_op(&op_a).unwrap();

        // Device B creates note B (different note — no conflict)
        let op_b = make_note_create(dev_b, clock_b.now(), note_b, book_id, "Note B");
        let result = engine.apply_op(&op_b).unwrap();
        assert!(result.was_applied());
        assert!(!result.has_conflicts());

        let count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM notes WHERE book_id = ?1",
                params![book_id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn apply_op_is_idempotent() {
        let db = setup_db();
        let engine = MergeEngine::new(&db);
        let dev_a = Uuid::now_v7();
        let mut clock_a = make_clock(&dev_a);
        let book_id = Uuid::now_v7();

        let create = make_book_create(dev_a, clock_a.now(), book_id, "Dune");

        // Apply the same create op twice
        let r1 = engine.apply_op(&create).unwrap();
        assert!(r1.was_applied());

        // Applying it again changes nothing (the op log dedups before this; see
        // `SyncRepository::apply_remote_op`).
        engine.apply_op(&create).unwrap();
        let title: String = db
            .conn
            .query_row("SELECT title FROM books", [], |r| r.get(0))
            .unwrap();
        assert_eq!(title, "Dune");
        let conflicts: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM sync_conflicts", [], |r| r.get(0))
            .unwrap();
        assert_eq!(conflicts, 0);

        // Only one book
        let count: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM books", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }
}
