//! The reading history a Goodreads row carries beyond the book itself (#293,
//! `specs/001-lossless-goodreads-import`, ADR-018): written for new books and, fill-only, for
//! books already in the library.

use chrono::{DateTime, Utc};
use rusqlite::OptionalExtension;
use toku_core::{EntityType, OpType, ReadingSession};
use toku_db::{BookRepository, Database, SyncRepository};
use uuid::Uuid;

use crate::ImportError;
use crate::common::goodreads_child_id;
use crate::goodreads_text::review_to_text;

/// Record a finished read on `finished` (12:00 UTC on the Goodreads date) with an unknown start
/// (`data-model.md` ReadingSession field rules). Its id is derived from the book and the date,
/// so a re-import recognizes it.
pub(super) fn add_read(
    db: &Database,
    book_id: &Uuid,
    finished: DateTime<Utc>,
) -> Result<(), ImportError> {
    let day = finished.date_naive().to_string();
    let mut session = ReadingSession::new(*book_id);
    session.id = goodreads_child_id(book_id, "read", Some(&day));
    session.started_at = None;
    session.finished_at = Some(finished);
    session.created_at = finished;
    BookRepository::new(db).create_reading_session(&session)?;
    Ok(())
}

/// What a Goodreads row carries beyond the book's own catalogue fields.
#[derive(Debug, Default)]
pub(super) struct RowHistory {
    /// The Goodreads Date Read at 12:00 UTC.
    pub date_read: Option<DateTime<Utc>>,
    /// My Review as plain text (`data-model.md` Review.content).
    pub review: Option<String>,
    /// Private Notes, trimmed (`data-model.md` Note.content).
    pub note: Option<String>,
    /// The Goodreads Date Added at 12:00 UTC (`data-model.md` Book.created_at).
    pub date_added: Option<DateTime<Utc>>,
    /// Trimmed, non-empty (`data-model.md` Book.publisher).
    pub publisher: Option<String>,
    /// At least 1 (`data-model.md` Book.read_count).
    pub read_count: Option<i32>,
}

impl RowHistory {
    /// The review and note of a row (raw cell values); empty ones are dropped. The Spoiler
    /// column isn't read: it only controls what other Goodreads users see (D6).
    pub(super) fn with_texts(mut self, review: Option<&str>, notes: Option<&str>) -> Self {
        self.review = review.and_then(review_to_text);
        self.note = notes
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        self
    }
}

/// Write everything the row carries for a book this import just created.
pub(super) fn add_new(
    db: &Database,
    book_id: &Uuid,
    history: &RowHistory,
) -> Result<(), ImportError> {
    if let Some(finished) = history.date_read {
        add_read(db, book_id, finished)?;
    }
    if let Some(review) = &history.review {
        toku_db::insert_review(
            db,
            &goodreads_child_id(book_id, "review", None),
            book_id,
            review,
        )?;
    }
    if let Some(note) = &history.note {
        toku_db::insert_note(
            db,
            &goodreads_child_id(book_id, "note", None),
            book_id,
            note,
        )?;
    }
    Ok(())
}

/// Fill-only backfill for a book already in the library (research R3): add what the row has
/// and the book is missing, never change a value it has, and leave deleted books alone.
/// Returns whether anything was added.
pub(super) fn fill_existing(
    db: &Database,
    book_id: &Uuid,
    history: &RowHistory,
) -> Result<bool, ImportError> {
    let deleted: bool = db.conn.query_row(
        "SELECT deleted_at IS NOT NULL FROM books WHERE id = ?1",
        [book_id.to_string()],
        |r| r.get(0),
    )?;
    if deleted {
        return Ok(false);
    }
    let mut gained = fill_book_fields(db, book_id, history)?;
    if let Some(finished) = history.date_read
        && !has_read_on(db, book_id, finished)?
    {
        add_read(db, book_id, finished)?;
        gained = true;
    }
    // At most one review per book; any review, even one the reader deleted, blocks it.
    if let Some(review) = &history.review
        && !toku_db::book_has_review(db, book_id)?
    {
        toku_db::insert_review(
            db,
            &goodreads_child_id(book_id, "review", None),
            book_id,
            review,
        )?;
        gained = true;
    }
    // The Goodreads note has a stable id: once added (and then edited or deleted), it stays
    // the reader's.
    let note_id = goodreads_child_id(book_id, "note", None);
    if let Some(note) = &history.note
        && !toku_db::note_exists(db, &note_id)?
    {
        toku_db::insert_note(db, &note_id, book_id, note)?;
        gained = true;
    }
    Ok(gained)
}

/// Whether the book already has a reading that finished on `finished`'s UTC day.
fn has_read_on(
    db: &Database,
    book_id: &Uuid,
    finished: DateTime<Utc>,
) -> Result<bool, ImportError> {
    let start = finished
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .unwrap_or_default()
        .and_utc();
    let end = start + chrono::Duration::days(1);
    let mut stmt = db.conn.prepare_cached(
        "SELECT finished_at FROM reading_sessions WHERE book_id = ?1 AND finished_at IS NOT NULL",
    )?;
    let finishes = stmt.query_map([book_id.to_string()], |r| r.get::<_, String>(0))?;
    for f in finishes {
        if let Ok(at) = DateTime::parse_from_rfc3339(&f?) {
            let at = at.with_timezone(&Utc);
            if at >= start && at < end {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Fill the book's publisher, read count, and (for a book a Goodreads import created) date
/// added when they're missing and the reader never set them (no provenance row: a field the
/// reader cleared keeps its row). Writes provenance, then one Book Update op with the fields.
fn fill_book_fields(
    db: &Database,
    book_id: &Uuid,
    history: &RowHistory,
) -> Result<bool, ImportError> {
    let id = book_id.to_string();
    let (publisher, read_count, created_at): (Option<String>, Option<i64>, String) =
        db.conn.query_row(
            "SELECT publisher, read_count, created_at FROM books WHERE id = ?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
    let untouched = |field: &str| -> Result<bool, ImportError> {
        Ok(db
            .conn
            .query_row(
                "SELECT 1 FROM metadata_provenance WHERE book_id = ?1 AND field_name = ?2",
                [id.as_str(), field],
                |_| Ok(()),
            )
            .optional()?
            .is_none())
    };
    let mut fields = serde_json::Map::new();
    if let Some(p) = &history.publisher
        && publisher.is_none()
        && untouched("publisher")?
    {
        fields.insert("publisher".into(), serde_json::json!(p));
    }
    if let Some(n) = history.read_count
        && read_count.is_none()
        && untouched("read_count")?
    {
        fields.insert("read_count".into(), serde_json::json!(n));
    }
    if let Some(added) = history.date_added
        && DateTime::parse_from_rfc3339(&created_at).is_ok_and(|c| added < c)
        && untouched("created_at")?
        && created_by_goodreads_import(db, &id)?
    {
        fields.insert("created_at".into(), serde_json::json!(added.to_rfc3339()));
    }
    if fields.is_empty() {
        return Ok(false);
    }
    for (field, value) in &fields {
        // `field` is one of the three names above.
        db.conn.execute(
            &format!("UPDATE books SET {field} = ?1, updated_at = ?2 WHERE id = ?3"),
            rusqlite::params![
                value
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| value.as_i64().map(|n| n.to_string())),
                Utc::now().to_rfc3339(),
                id
            ],
        )?;
        crate::common::set_provenance(&db.conn, book_id, field, "goodreads_import")?;
    }
    SyncRepository::new(db).emit_local_op(
        EntityType::Book,
        *book_id,
        OpType::Update,
        Some(serde_json::Value::Object(fields)),
    )?;
    Ok(true)
}

/// Whether a Goodreads import created the book (so its date added is the import's, not the
/// reader's).
fn created_by_goodreads_import(db: &Database, book_id: &str) -> Result<bool, ImportError> {
    Ok(db
        .conn
        .query_row(
            "SELECT 1 FROM import_books ib JOIN import_logs l ON l.id = ib.import_id
             WHERE ib.book_id = ?1 AND l.source = 'goodreads' LIMIT 1",
            [book_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}
