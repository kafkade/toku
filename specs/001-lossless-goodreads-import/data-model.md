# Data model: Lossless Goodreads import

Changes for [plan.md](plan.md). Decisions are in [research.md](research.md). Wire and backup shapes are in [contracts/](contracts/).

## Migration V26 (`crates/toku-db/migrations/V26__lossless_goodreads.sql`)

| Change | Detail |
| --- | --- |
| `books.publisher` | `TEXT`, nullable. New column. |
| `books.read_count` | `INTEGER`, nullable, `CHECK (read_count IS NULL OR read_count >= 1)`. New column. |
| `reading_sessions.started_at` | `NOT NULL` dropped by a table rebuild; all other columns, the `book_id` foreign key with `ON DELETE CASCADE`, and `idx_reading_sessions_book` are unchanged. `reading_progress.session_id` links are saved before the rebuild and restored after (research R2). |

Existing rows keep their values. No data is rewritten apart from the session copy.

## Core model (`toku-core`)

| Type | Change |
| --- | --- |
| `Book` | `publisher: Option<String>`, `read_count: Option<i32>`; `Book::new` defaults both to `None`. |
| `ReadingSession` | `started_at: Option<DateTime<Utc>>`. `ReadingSession::new` still sets `Some(now)`; only imports create `None`. |
| `BookRow` (backup) | `publisher`, `read_count`, both `#[serde(default)]`. |
| `ReadingSessionRow` (backup) | `started_at: String` unchanged; adds `#[serde(default)] start_unknown: bool` ([contract](contracts/sync-and-backup-encoding.md)). |
| Statistics | Average days to finish and reading speed skip sessions with no start. Year and month counts already use `finished_at` and are unchanged. |

## Entities written by the Goodreads importer

| Goodreads column | Stored as | Rules |
| --- | --- | --- |
| Date Read (`YYYY/MM/DD`) | `reading_sessions` row: `started_at = NULL`, `finished_at = <date>T12:00:00Z`, `created_at = finished_at`, other fields `NULL` | One per row with a valid, non-future date. Skipped when the book already has a session finished that UTC day. Book status still comes from Exclusive Shelf. |
| Date Added | New book: `books.created_at = <date>T12:00:00Z`. Existing book: see the D1 rules in research R3 | Provenance `created_at` = `goodreads_import`. Missing or invalid: the import time, as today. |
| Publisher | `books.publisher` (trimmed; empty means none) | Provenance `publisher` = `goodreads_import`. |
| Read Count | `books.read_count` when it parses to an integer ≥ 1 | Provenance `read_count` = `goodreads_import`. 0 or empty: not stored, no warning. |
| My Review | `reviews` row: `content` = converted plain text (research R8), `rating = NULL` | At most one review per book; the book's rating stays on `books.rating`. Nothing when empty after conversion. |
| Private Notes | `notes` row: `content` = trimmed text | One per book, with a deterministic id (research R4). Nothing when empty. |
| Spoiler | Not read | D6 X. |

The ids of imported sessions, reviews, and notes are deterministic (research R4).

### Field rules

Canonical rules for each field the importer writes. Tasks cite these by `Entity.field`.

| Field | Rule |
| --- | --- |
| ReadingSession.started_at | `None` for every imported read |
| ReadingSession.finished_at | The Date Read at 12:00:00 UTC; never after the import's start |
| ReadingSession.created_at | Equal to `ReadingSession.finished_at` |
| ReadingSession.start_page, end_page, rating, notes | `NULL` |
| Book.created_at | New book: Date Added at 12:00:00 UTC, else the import time. Existing book: filled only under research R3. Provenance `goodreads_import` when set from Date Added |
| Book.publisher | Trimmed Publisher; empty means `NULL`. Provenance `goodreads_import` |
| Book.read_count | Read Count when it parses to an integer ≥ 1, else `NULL`. Provenance `goodreads_import` |
| Review.content | My Review converted by research R8; nothing stored when the result is empty |
| Review.rating | `NULL` (the rating stays on `Book.rating`) |
| Review.created_at, Review.updated_at | The import time |
| Note.content | Private Notes trimmed; nothing stored when empty |
| Note.created_at, Note.updated_at | The import time |

## Validation

- Dates must match `YYYY/MM/DD`, be real calendar dates, and not be after the import's start; otherwise the field is skipped and counted in one warning per field: "Date Read on N books couldn't be read" and "Date Added on N books couldn't be read".
- Text is stored as UTF-8 exactly as converted; no length limit (matching existing `notes` and `reviews`).
- A row's failures never stop the rest of the row, nor other rows (today's behavior for invalid ratings and ISBNs).

## State and sync

- Imported finished sessions never change `books.status` and don't open or close an attempt. `current_attempt` prefers the newest open session (research R5).
- Every insert or field fill emits a sync op inside the import transaction; see [contracts/sync-and-backup-encoding.md](contracts/sync-and-backup-encoding.md).
- `ImportReport.updated` counts existing books that gained at least one item ([contracts/import-report.md](contracts/import-report.md)).
