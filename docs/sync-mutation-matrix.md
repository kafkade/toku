# Sync mutation matrix

Every write the alpha makes to a syncable relationship, the ops it emits, and what a peer does
with them (R-11, ADR-017 D-12, #286). Merge rules are in
[ADR-006's amendment](adr/006-sync-strategy.md#amendment--2026-12-05-order-independent-merge-284).
Each row has a two-device round-trip test in `crates/toku-db/tests/sync_relationships.rs` or
`crates/toku-import/tests/sync_import.rs` (the Goodreads history: `import_history_reaches_second_device`
and `backfilled_history_reaches_second_device`; notes and reviews on enrollment:
`sync_backfill_includes_notes_and_reviews`).

Ops are emitted in the same transaction as the local write, and only when sync is set up (a
device exists). Writers emit through the same repository helpers, so a new writer gets the
same ops.

| Mutation | Ops emitted | Provenance | Search index |
|---|---|---|---|
| **Add a book** (`add_book_full`: scan, ISBN, search, manual) | Book Create; BookAuthor Create per author (position = order); BookIdentifier Create per ISBN form (ISBN-13 and ISBN-10); Session Create when added as Reading | Origin records the real source (`user`, `open_library`, `open_library_work`); a peer adds a `sync` row only where none exists | Origin and peer rebuild `search_text` from title, subtitle, description, and authors |
| **Import from Goodreads** (#293) | Per new book: Book Create (with `publisher`, `read_count`, and the Date Added as `created_at` when the row has them), BookAuthor Create per author, BookIdentifier Create per valid ISBN and for its Goodreads id, Tag Create per shelf tag; Session Create for a valid Date Read (finish at 12:00 UTC; the unknown start is sent as the finish plus `start_unknown`, ADR-018); Review Create for My Review; Note Create for Private Notes. A row matched by ISBN: BookIdentifier Create for its Goodreads id, then as for a row matched by Goodreads id. A row matched by Goodreads id (fill-only): only what the book is missing — one Book Update with `publisher`, `read_count`, or `created_at`; Session Create for a read on a UTC day it has none; Review Create when it has no review (even a deleted one); Note Create when its Goodreads note never existed. Nothing when nothing is missing | Origin: `goodreads_import` for each field it sets or fills; a field with any provenance row is never filled; peer: `sync` where none exists | As for add |
| **Edit** (status, rating, metadata, author list, tags, shelves, ISBNs) | Book Update with `_base` (status, rating, or the metadata fields that changed: `update_book_metadata`; the app's edit screen saves metadata, tags, and shelves in one transaction with `edit_book`, checked against the values the user saw); BookAuthor Delete for each author removed and Create for each author in the new list (with its position); Tag Create/Delete (`set_book_tags`); Shelf Create (`create_shelf`, or a new name in `set_book_shelves`); ShelfBook Create/Delete; BookIdentifier Create (`add_isbn`, `claim_isbn`) | A metadata edit records `user` with the override flag for each changed field (`authors` for the list). Sync never changes a provenance row's source or user-override flag; it records the newest `sync_hlc` | Rebuilt when a title, subtitle, description, or author link changes |
| **Delete** | Book Delete (tombstone; its ISBNs and Goodreads id go to a live book that links them, if any); Shelf Delete (hides the shelf's earlier memberships for good); ShelfBook/Tag Delete; Progress Delete | Unchanged | A deleted book is hidden; its `search_text` stays |
| **Enroll** (first sync setup: backfill) | Create ops for every live book, session, progress entry, tag, author link, identifier (ISBNs and Goodreads id), shelf (smart shelves with their filter), membership, note, and review the device has no record of; running it again emits nothing | Unchanged | Unchanged on the origin; peers rebuild as for add |
| **Restore** (backup) | None: a restored library has no sync enrollment, op log, or link state. Turning sync on again enrolls it (row above) | From the backup | From the backup |

## Not covered

- **Series** links aren't written by the alpha; they sync with Work in #208.
- **Merging two books** (`toku` CLI, a developer tool) moves sessions, progress, tags, authors,
  and ISBNs without ops; libraries synced while using it must reseed (#212).
