//! Notes and reviews written outside sync: today only the Goodreads import (#293) adds them.
//! Each insert emits the same Create op the sync merge already applies (`book_id`, `content`,
//! and for reviews `rating`), so the rows reach the reader's other devices.

use rusqlite::{OptionalExtension, params};
use toku_core::{EntityType, OpType};
use uuid::Uuid;

use crate::{Database, DbError, SyncRepository};

/// Add a note to a book.
pub fn insert_note(db: &Database, id: &Uuid, book_id: &Uuid, content: &str) -> Result<(), DbError> {
    let now = chrono::Utc::now().to_rfc3339();
    db.conn.execute(
        "INSERT INTO notes (id, book_id, content, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![id.to_string(), book_id.to_string(), content, now],
    )?;
    SyncRepository::new(db).emit_local_op(
        EntityType::Note,
        *id,
        OpType::Create,
        Some(note_op_fields(book_id, content)),
    )
}

/// Add a review (text only; the book's rating stays on the book) to a book.
pub fn insert_review(
    db: &Database,
    id: &Uuid,
    book_id: &Uuid,
    content: &str,
) -> Result<(), DbError> {
    let now = chrono::Utc::now().to_rfc3339();
    db.conn.execute(
        "INSERT INTO reviews (id, book_id, content, rating, created_at, updated_at)
         VALUES (?1, ?2, ?3, NULL, ?4, ?4)",
        params![id.to_string(), book_id.to_string(), content, now],
    )?;
    SyncRepository::new(db).emit_local_op(
        EntityType::Review,
        *id,
        OpType::Create,
        Some(review_op_fields(book_id, Some(content), None)),
    )
}

/// Whether the book has a review, including one the reader deleted (its tombstone).
pub fn book_has_review(db: &Database, book_id: &Uuid) -> Result<bool, DbError> {
    Ok(db
        .conn
        .query_row(
            "SELECT 1 FROM reviews WHERE book_id = ?1 LIMIT 1",
            [book_id.to_string()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Whether a note with this id exists, including a deleted one (its tombstone).
pub fn note_exists(db: &Database, id: &Uuid) -> Result<bool, DbError> {
    Ok(db
        .conn
        .query_row(
            "SELECT 1 FROM notes WHERE id = ?1",
            [id.to_string()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Create-op fields of a note (the shape `merge_note_create` reads).
pub(crate) fn note_op_fields(book_id: &Uuid, content: &str) -> serde_json::Value {
    serde_json::json!({ "book_id": book_id.to_string(), "content": content })
}

/// Create-op fields of a review (the shape `merge_review_create` reads).
pub(crate) fn review_op_fields(
    book_id: &Uuid,
    content: Option<&str>,
    rating: Option<i64>,
) -> serde_json::Value {
    serde_json::json!({ "book_id": book_id.to_string(), "content": content, "rating": rating })
}
