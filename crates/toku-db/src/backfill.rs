//! First-opt-in op-backfill (#199, ADR-013 D2).
//!
//! When a user opts into sync, every syncable row created *before* opt-in has no
//! op in the log — a device identity is created *by* opt-in, and #194's
//! op-emission is a no-op until then. Backfill closes that boundary: it
//! synthesizes `Create` ops for the existing rows of the syncable entity types
//! (Book, Session, Progress, Tag; since #286, author links, identifiers — ISBNs and
//! Goodreads ids — shelves, and shelf memberships; and since #293, notes and reviews) and
//! stages them so the normal push pipeline uploads them.
//!
//! Design notes:
//!
//! * **Same ops as ongoing sync.** Ops are emitted through the same
//!   [`SyncRepository::emit_local_op`] choke-point normal mutations use, with
//!   field payloads built by the shared `*_op_fields` helpers — there is no
//!   second, divergent "snapshot subset" that could drift from the op stream
//!   (the failure ADR-013 flags with `compact`).
//! * **Dependency order.** Books are emitted before Sessions/Progress/Tags so
//!   the monotonic HLC guarantees a parent Book Create sorts before the child
//!   ops that reference it on the receiving device.
//! * **Idempotent.** An entity that already has a `Create` op (for relationships: any
//!   recorded write to the link) is skipped, so
//!   re-running backfill (or backfilling a library that already emitted some ops
//!   through ongoing edits) never duplicates.
//! * **Live rows only.** Soft-deleted books (and their children) are skipped —
//!   there is nothing on the server for a pre-opt-in tombstone to delete.

use std::collections::HashSet;

use toku_core::{EntityType, OpType};

use crate::merge::{author_key, identifier_key};
use crate::notes_reviews::{note_op_fields, review_op_fields};
use crate::repo::{
    author_op_fields, book_op_fields, identifier_op_fields, progress_op_fields, session_op_fields,
    shelf_book_op_fields, shelf_op_fields, tag_op_fields,
};
use crate::sync_state;
use crate::{BookRepository, Database, DbError, SyncRepository};

/// Per-entity tally of ops synthesized by [`backfill_sync_ops`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackfillCounts {
    pub books: usize,
    pub sessions: usize,
    pub progress: usize,
    pub tags: usize,
    pub authors: usize,
    pub identifiers: usize,
    pub shelves: usize,
    pub memberships: usize,
    pub notes: usize,
    pub reviews: usize,
}

impl BackfillCounts {
    /// Total ops synthesized across all entity types.
    pub fn total(&self) -> usize {
        self.books
            + self.sessions
            + self.progress
            + self.tags
            + self.authors
            + self.identifiers
            + self.shelves
            + self.memberships
            + self.notes
            + self.reviews
    }
}

/// Synthesize `Create` ops for existing syncable rows that don't already have
/// one, staging them for the next push. Returns a per-entity tally.
///
/// A no-op that returns zero counts when no device identity is configured: op
/// emission requires a device (offline-first), and the caller only invokes this
/// at the opt-in boundary once a device exists. Runs in a single transaction so
/// a partial failure rolls back cleanly and can be retried.
pub fn backfill_sync_ops(db: &Database) -> Result<BackfillCounts, DbError> {
    let sync = SyncRepository::new(db);

    // Offline-first: without a device, emit_local_op is a no-op, so there is
    // nothing honest to count. Bail early rather than report phantom ops.
    if sync.get_device()?.is_none() {
        return Ok(BackfillCounts::default());
    }

    if db.conn.is_autocommit() {
        let tx = db.conn.unchecked_transaction()?;
        let counts = backfill_inner(db, &sync)?;
        tx.commit()?;
        Ok(counts)
    } else {
        backfill_inner(db, &sync)
    }
}

fn backfill_inner(db: &Database, sync: &SyncRepository) -> Result<BackfillCounts, DbError> {
    let existing = ExistingCreateOps::load(db)?;
    let repo = BookRepository::new(db);
    let mut counts = BackfillCounts::default();

    // Live books first so their Create ops sort ahead of child ops by HLC.
    let books = repo.list_books()?;
    let live_book_ids: HashSet<String> = books.iter().map(|b| b.id.to_string()).collect();
    for book in &books {
        if existing.books.contains(&book.id.to_string()) {
            continue;
        }
        sync.emit_local_op(
            EntityType::Book,
            book.id,
            OpType::Create,
            Some(book_op_fields(book)),
        )?;
        counts.books += 1;
    }

    // Reading sessions belonging to a live book.
    for session in repo.list_reading_sessions()? {
        if !live_book_ids.contains(&session.book_id.to_string()) {
            continue;
        }
        if existing.sessions.contains(&session.id.to_string()) {
            continue;
        }
        sync.emit_local_op(
            EntityType::Session,
            session.id,
            OpType::Create,
            Some(session_op_fields(&session)),
        )?;
        counts.sessions += 1;
    }

    // Reading progress and tags are read per book (both are keyed on the book).
    for book in &books {
        for progress in repo.get_reading_log(&book.id)? {
            if existing.progress.contains(&progress.id.to_string()) {
                continue;
            }
            sync.emit_local_op(
                EntityType::Progress,
                progress.id,
                OpType::Create,
                Some(progress_op_fields(&progress)),
            )?;
            counts.progress += 1;
        }

        let book_id = book.id.to_string();
        for tag in repo.get_book_tags(&book.id)? {
            let key = (
                book_id.clone(),
                tag.name.clone(),
                tag.tag_type.as_str().to_string(),
            );
            if existing.tags.contains(&key) {
                continue;
            }
            sync.emit_local_op(
                EntityType::Tag,
                book.id,
                OpType::Create,
                Some(tag_op_fields(&tag.name, tag.tag_type)),
            )?;
            counts.tags += 1;
        }
    }

    // Relationships: skipped when this device already recorded a write to the link.
    let known = |kind: &str, parent: &str, key: &str| -> Result<bool, DbError> {
        Ok(sync_state::link(db, kind, parent, key)?.is_some())
    };
    for shelf in repo.list_shelves()? {
        if known("shelf", &shelf.name, "")? {
            continue;
        }
        sync.emit_local_op(
            EntityType::Shelf,
            shelf.id,
            OpType::Create,
            Some(shelf_op_fields(&shelf)),
        )?;
        counts.shelves += 1;
    }
    for book in &books {
        let book_id = book.id.to_string();
        for (author, link) in repo.get_book_authors(&book.id)? {
            if known(
                "book_author",
                &book_id,
                &author_key(link.role.as_str(), &author.name),
            )? {
                continue;
            }
            sync.emit_local_op(
                EntityType::BookAuthor,
                book.id,
                OpType::Create,
                Some(author_op_fields(&author, link.role, link.position)),
            )?;
            counts.authors += 1;
        }
        let goodreads: Option<String> = db.conn.query_row(
            "SELECT goodreads_id FROM books WHERE id = ?1",
            [&book_id],
            |r| r.get(0),
        )?;
        let isbns = repo
            .get_book_isbns(&book.id)?
            .into_iter()
            .filter(|i| toku_core::Isbn::parse(i).is_ok_and(|p| p.as_str() == i))
            .map(|i| ("isbn", i));
        for (scheme, value) in isbns.chain(goodreads.map(|g| ("goodreads", g))) {
            if known("book_identifier", &book_id, &identifier_key(scheme, &value))? {
                continue;
            }
            sync.emit_local_op(
                EntityType::BookIdentifier,
                book.id,
                OpType::Create,
                Some(identifier_op_fields(scheme, &value)),
            )?;
            counts.identifiers += 1;
        }
        for shelf in repo.get_book_shelves(&book.id)? {
            if known("shelf_book", &book_id, &shelf.name)? {
                continue;
            }
            sync.emit_local_op(
                EntityType::ShelfBook,
                book.id,
                OpType::Create,
                Some(shelf_book_op_fields(&shelf.name)),
            )?;
            counts.memberships += 1;
        }
    }

    // Notes and reviews of live books, not deleted themselves.
    let mut stmt = db.conn.prepare(
        "SELECT 'note', n.id, n.book_id, n.content, NULL FROM notes n
         JOIN books b ON b.id = n.book_id
         WHERE n.deleted_at IS NULL AND b.deleted_at IS NULL
         UNION ALL
         SELECT 'review', r.id, r.book_id, r.content, r.rating FROM reviews r
         JOIN books b ON b.id = r.book_id
         WHERE r.deleted_at IS NULL AND b.deleted_at IS NULL
         ORDER BY 1, 2",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (kind, id, book_id, content, rating) in rows {
        let (Ok(id), Ok(book_id)) = (uuid::Uuid::parse_str(&id), uuid::Uuid::parse_str(&book_id))
        else {
            continue;
        };
        if kind == "note" {
            if existing.notes.contains(&id.to_string()) {
                continue;
            }
            let fields = note_op_fields(&book_id, content.as_deref().unwrap_or(""));
            sync.emit_local_op(EntityType::Note, id, OpType::Create, Some(fields))?;
            counts.notes += 1;
        } else {
            if existing.reviews.contains(&id.to_string()) {
                continue;
            }
            let fields = review_op_fields(&book_id, content.as_deref(), rating);
            sync.emit_local_op(EntityType::Review, id, OpType::Create, Some(fields))?;
            counts.reviews += 1;
        }
    }

    Ok(counts)
}

/// The set of entities that already carry a `Create` op, used to make backfill
/// idempotent. Book/Session/Progress are keyed by `entity_id`; Tag is keyed by
/// `(book_id, tag_name, tag_type)` since many tag ops share one book id.
struct ExistingCreateOps {
    books: HashSet<String>,
    sessions: HashSet<String>,
    progress: HashSet<String>,
    tags: HashSet<(String, String, String)>,
    notes: HashSet<String>,
    reviews: HashSet<String>,
}

impl ExistingCreateOps {
    fn load(db: &Database) -> Result<Self, DbError> {
        let mut out = Self {
            books: HashSet::new(),
            sessions: HashSet::new(),
            progress: HashSet::new(),
            tags: HashSet::new(),
            notes: HashSet::new(),
            reviews: HashSet::new(),
        };

        let mut stmt = db.conn.prepare(
            "SELECT entity_type, entity_id, fields_json
             FROM sync_ops WHERE op_type = 'create'",
        )?;
        let rows = stmt.query_map([], |row| {
            let entity_type: String = row.get(0)?;
            let entity_id: String = row.get(1)?;
            let fields_json: Option<String> = row.get(2)?;
            Ok((entity_type, entity_id, fields_json))
        })?;

        for row in rows {
            let (entity_type, entity_id, fields_json) = row?;
            match entity_type.as_str() {
                "book" => {
                    out.books.insert(entity_id);
                }
                "session" => {
                    out.sessions.insert(entity_id);
                }
                "progress" => {
                    out.progress.insert(entity_id);
                }
                "note" => {
                    out.notes.insert(entity_id);
                }
                "review" => {
                    out.reviews.insert(entity_id);
                }
                "tag" => {
                    if let Some((name, ty)) = tag_key_from_fields(fields_json.as_deref()) {
                        out.tags.insert((entity_id, name, ty));
                    }
                }
                _ => {}
            }
        }

        Ok(out)
    }
}

/// Extract `(tag_name, tag_type)` from a Tag op's `fields_json`, if present.
fn tag_key_from_fields(fields_json: Option<&str>) -> Option<(String, String)> {
    let raw = fields_json?;
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let name = value.get("tag_name")?.as_str()?.to_string();
    let ty = value.get("tag_type")?.as_str()?.to_string();
    Some((name, ty))
}
