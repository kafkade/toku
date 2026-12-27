mod add_book;
mod backfill;
pub mod covers;
#[cfg(feature = "sqlcipher")]
pub mod crypt_migrate;
mod database;
mod edit_book;
mod enrollment;
mod error;
pub mod fixtures;
mod legacy;
mod library_check;
mod library_io;
mod library_query;
mod merge;
mod notes_reviews;
pub mod reading;
mod repo;
mod snapshot;
mod sync_repo;

pub use add_book::{
    AddOutcome, NewBook, NewBookSource, add_book_full, claim_isbn, find_owned_isbns,
    live_isbn_owners,
};
pub use backfill::{BackfillCounts, backfill_sync_ops};
pub use database::{Database, LIBRARY_MIGRATIONS};
#[cfg(feature = "sqlcipher")]
pub use database::{process_db_key, set_process_db_key};
pub use edit_book::{
    BookEdit, BookEditRequest, ContributorEdit, EditOutcome, change_book_shelves, change_book_tags,
    create_shelf, edit_book, set_book_shelves, set_book_tags, update_book_metadata,
};
pub use enrollment::{AppliedEvent, apply_enrollment_event, library_has_books, load_enrollment};
pub use error::DbError;
pub use library_check::{
    LIBRARY_COUNT_TABLES, LibraryInspection, MIN_MOVABLE_SCHEMA_VERSION, compact_copy,
    current_schema_version, inspect_library, normalize_to_single_file,
};
pub use library_io::{LibraryIo, RestoreMode, RestoreResult};
pub use library_query::{
    BookDetail, BookListItem, BookPage, BookQuery, BookSort, BookTag, Contributor,
    DEFAULT_PAGE_SIZE, MAX_PAGE_SIZE, NowReading, NowReadingItem, ProgressEntry, SessionEntry,
    ShelfSummary, book_detail, fts_expression, list_shelves_with_counts, now_reading, query_books,
};
pub use merge::MergeEngine;
pub use notes_reviews::{book_has_review, insert_note, insert_review, note_exists};
mod sync_state;
pub use reading::{FinishInput, ReadingTracker, available_transitions};
pub use repo::{
    BookRepository, author_op_fields, book_op_fields, identifier_op_fields, progress_op_fields,
    session_op_fields, shelf_book_op_fields, shelf_op_fields, tag_op_fields,
};
pub use snapshot::SnapshotRepository;
pub use sync_repo::{ApplyReport, ConflictKeep, ReplayReport, SyncConflict, SyncRepository};
