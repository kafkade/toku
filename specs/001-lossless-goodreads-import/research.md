# Research: Lossless Goodreads import

Phase 0 findings for [plan.md](plan.md). Each item resolves an unknown the accepted spec left to planning. Citations are to the code as of 2026-12-14.

## R1: How an unknown start is stored, synced, and backed up (D2)

- **Decision**: Store an unknown start as `NULL` in `reading_sessions.started_at` (D2 option A). On the wire (Session Create op fields) and in backups and snapshots (`ReadingSessionRow`), keep `started_at` a non-null string and set it to the finish instant, and add `"start_unknown": true`. Builds with this feature read the flag and store `NULL`; older builds ignore the unknown key and store a zero-length read (start = finish).
- **Rationale**: Older builds fail on a missing or null start, and that failure is not a clean pause:
  - Sync: `merge_session_create` returns `DbError::InvalidOperation("session missing started_at")` (`crates/toku-db/src/merge.rs:518-521`), and `apply_remote_op` rolls back and retries the op from scratch (`crates/toku-db/src/sync_repo.rs:207-213`), so an older device would fail on that op on every sync.
  - Backup: `ReadingSessionRow.started_at` is a required `String` (`crates/toku-core/src/backup_schema.rs:358-361`), so an older build would fail to deserialize the whole backup.
  - R-13's suspension (#278) doesn't exist yet. The flag keeps both formats readable by the previous build and keeps `BACKUP_FORMAT_VERSION` at 2, which is what ADR-012 asks of additive changes (`docs/adr/012-canonical-lossless-backup.md:198-210`).
- **Alternatives considered**:
  - Send `null` and bump the formats. This needs `BACKUP_FORMAT_VERSION` 3. Today's check refuses both older (`UnsupportedVersion`) and newer (`FutureVersion`) versions (`crates/toku-export/src/backup.rs:270-282`), so the new build would also need a reader for format 2. An older device would still fail on the session ops until #278 lands.
  - D2 option D (start = finish plus a marker column). The maintainer chose A.
- **Lasting trade-off**: recorded as draft [ADR-018](../../docs/adr/018-imported-reading-history.md).

## R2: Rebuilding `reading_sessions` without losing progress links

- **Decision**: Migration V26 rebuilds `reading_sessions` (create `reading_sessions_new` with `started_at TEXT` nullable, copy, drop, rename, recreate `idx_reading_sessions_book`). It first copies `reading_progress (id, session_id)` into a temporary table and restores `session_id` after the rename.
- **Rationale**: SQLite can't drop `NOT NULL` in place. `Database::open` turns `foreign_keys` on before it runs migrations (`crates/toku-db/src/database.rs:113-116`, `:138-141`). While foreign keys are on, `DROP TABLE reading_sessions` performs an implicit delete, and `reading_progress.session_id ... ON DELETE SET NULL` (`crates/toku-db/migrations/V6__reading_progress.sql`) would clear every link that V21 created. `PRAGMA foreign_keys` can't be changed inside the migration's transaction. Earlier rebuilds (V9 `tags`, V24 `sync_ops`) had no child tables, so they didn't hit this.
- **Alternatives considered**:
  - Turn foreign keys off around migrations in `Database::open`. That changes every open path, including SQLCipher (`database.rs:60`), for one migration.
  - Edit the schema with `writable_schema`. Unsafe and unsupported.
- **To verify in implementation**: whether refinery wraps each migration in a transaction (no `set_grouped` call; `refinery` in `Cargo.lock`). The migration is written to be correct either way, and a test opens a V25 database containing linked progress and asserts the links survive.
- **Verified 2026-12-14** (refinery-core 0.10.1, `src/traits/sync.rs` `migrate` and `src/drivers/rusqlite.rs` `execute`): without `set_grouped`, each migration's SQL runs in its own transaction, and the row recording it in the schema history is written in a **second** transaction. A crash between the two would leave V26 applied but unrecorded, and the next open would fail on the duplicate `ADD COLUMN`; this risk already exists for V13 and V14 and isn't changed here. An older build opening a V26 database fails with refinery's `MissingVersion` (`abort_missing` defaults to true, `src/runner.rs`), so it refuses the library rather than using it. `v26_keeps_sessions_and_progress_links` fails without the save/restore (all three links become null) and passes with it.

## R3: Fill-only backfill rules and "already there" markers (D1)

- **Decision**: For a row whose book is already in the library (matched by Goodreads id, or linked by ISBN in the same run), add each missing item under these rules, then stop:

  | Item | Added only when | Marker that makes a re-run a no-op |
  | --- | --- | --- |
  | Finished read | The book has no session finished on the same UTC calendar date | The session itself |
  | Publisher, read count | The column is `NULL` **and** there's no `metadata_provenance` row for the field | The provenance row (a user clearing the field leaves one) |
  | Date added | The book was created by a Goodreads import (`import_books` joined to a `goodreads` import log), Date Added is earlier than `created_at`, and there's no `created_at` provenance row | The `goodreads_import` provenance row written with it |
  | Review | The book has no `reviews` row, live or tombstoned | Any review row, so a deleted review isn't brought back |
  | Private Notes | No `notes` row exists with the deterministic id for this book's Goodreads note (R4), live or tombstoned | That id |

  Soft-deleted books (`books.deleted_at`) are never touched.
- **Rationale**:
  - Sessions can't be deleted today: merge ignores session deletes, "sessions are never deleted" (`crates/toku-db/src/merge.rs:492-499`), and there's no session delete in the app. A same-date check is therefore enough. If session deletion is added later, it must leave a marker that this check consults (noted in ADR-018).
  - Book fields already use `metadata_provenance` to protect user edits (`crates/toku-import/src/common.rs:176-188`, `crates/toku-db/src/edit_book.rs:218-285`).
  - Notes and reviews have tombstones (`V15__notes_reviews_settings.sql`), and SQL doesn't enforce one review per book, so the importer checks for one.
- **Alternatives considered**:
  - Content equality for notes. If the reader edits the imported note, the next re-import would add it again.
  - A separate import-history table. Duplicates what provenance and tombstones already record.

## R4: Deterministic ids for imported child rows

- **Decision**: Imported sessions, reviews, and notes get ids derived from the book's id and the item: SHA-256 of `toku-goodreads:<book_id>:<kind>[:<date>]`, formatted as a version-8 UUID with `uuid::Builder::from_custom_bytes`. SHA-256 comes from the workspace's existing `sha2` dependency, so no new crate is added and `cargo deny` is unaffected.
- **Rationale**: The note marker (R3) needs a stable id that survives content edits. Deterministic ids also make a re-run's inserts collide instead of duplicating if a check is ever missed.
- **Alternatives considered**: enabling `uuid`'s `v5` feature. It pulls `sha1_smol`, a new crate in the shipped graph, which needs a `deny.toml` review.

## R5: Which session is the current attempt after a backfill

- **Decision**: Change `ReadingService::current_attempt` (`crates/toku-db/src/reading.rs:343-360`) to return the most recently created **open** session if there is one, otherwise the most recently created session. Imported sessions are also created with `created_at` equal to their finish instant, so history stays in reading order.
- **Rationale**: Today `current_attempt` returns the most recently created session. A backfill that adds a finished Goodreads read to a book the reader is reading in toku would hide the open attempt behind it. For any data the app itself produces, an open session is always the newest, so the change keeps current behavior and only fixes the import case.
- **Alternatives considered**: only backdating `created_at`. It fails when a Goodreads finish date is later than the open attempt's creation, for example a reread logged in both apps.

## R6: Reporting additions to books already in the library (FR-013)

- **Decision**: Count each existing book that gains at least one item in `ImportReport.updated` and sample it in `updated_samples`; both fields already exist (`crates/toku-import/src/common.rs:64-85`). The preview shows one line, for example "12 books already in your library get missing details", in `GoodreadsImportView`.
- **Rationale**: FFI already serializes `updated` (`crates/toku-ffi/src/lib.rs:769-808`), and the Swift model already decodes it (`toku-apple/TokuKit/Sources/TokuKit/Models/Collections.swift:71-108`); only the view lacks the line (`toku-apple/TokuKit/Sources/TokuKitUI/GoodreadsImportView.swift:261-306`). The preview is J2's import UI, not book detail, so it isn't part of D9's deferred display work.
- **Alternatives considered**: adding a new count field. Redundant with `updated`.

## R7: Date parsing and time of day (D8)

- **Decision**: Accept `YYYY/MM/DD` only, and store it as 12:00:00 UTC on that date. Count a book in one "unreadable date" warning when its Date Read or Date Added is a different shape, isn't a real date, or is in the future relative to the import's start; that field is skipped and the rest of the row imports.
- **Rationale**: Statistics group finishes by UTC year and month (`crates/toku-core/src/stats.rs:89-91`, `:469`), and the year list filters on `finished_at` (`crates/toku-db/src/repo.rs:1419-1434`). StoryGraph's parser stores midnight and accepts partial dates (`crates/toku-import/src/storygraph.rs:553-613`). Goodreads exports full dates, and D8 chose noon UTC, so the two importers don't share a parser.
- **Alternatives considered**: reusing `parse_storygraph_date`. It stores midnight and accepts `YYYY/MM` and `YYYY`, which would invent a day.

## R8: Review text conversion (D6)

- **Decision**: A small converter in `toku-import`, with no new dependency: `<br>`, `<br/>`, and `<br />` (any case) become newlines; other tags are removed; `&amp; &lt; &gt; &quot; &#39; &apos; &nbsp;` and numeric `&#NNN;` / `&#xHH;` entities are decoded; runs of more than two blank lines collapse; surrounding whitespace is trimmed. Empty results store nothing. The Spoiler column isn't read (D6 X).
- **Rationale**: There's no HTML helper in the workspace. `quick-xml` is in the lockfile but parses XML, not HTML. A full HTML parser for one column would add dependencies to the shipped graph.
- **Alternatives considered**: `html2text` or `ammonia`. Both are heavy and new to `deny.toml`.

## R9: Sync coverage

- **Decision**:
  - New books carry `publisher` and `read_count` in the Book Create fields (`book_op_fields`, `crates/toku-db/src/repo.rs:2206-2232`).
  - Backfilled book fields are emitted as Book Update ops. Add `publisher`, `read_count`, and `created_at` to `BOOK_FIELDS`, and `read_count` to `BOOK_INTEGER_FIELDS` (`crates/toku-db/src/merge.rs:35-60`).
  - Sessions, reviews, and notes are emitted as Create ops, with the R1 encoding for sessions.
  - `merge_session_create` honors `start_unknown`.
  - Notes and reviews are added to enrollment backfill (`crates/toku-db/src/backfill.rs:103-235`, which today covers books, sessions, progress, tags, shelves, author links, identifiers, and memberships, but not notes or reviews).
  - `docs/sync-mutation-matrix.md` gets updated Goodreads rows.
- **Rationale**: R-11 requires every relationship the alpha writes to sync. An older build skips unknown book fields in updates (`if !BOOK_FIELDS.contains(&field) { continue; }`, `merge.rs:213-238`), and its Create insert names only the columns it knows (`merge.rs:145-170`). Those are the safe behaviors D5 asked us to confirm; a test pins them.
- **Alternatives considered**: new entity types. Not needed: Note and Review already exist in `EntityType` and in merge (`merge.rs:883-1253`).

## R10: Undo of an import

- **Decision**: `undo_import` (`crates/toku-import/src/goodreads.rs:604-623`) deletes the notes and reviews of the books it removes before deleting the books.
- **Rationale**: `notes.book_id` and `reviews.book_id` reference `books` without `ON DELETE CASCADE` (`V15`), so with foreign keys on, undoing an import that wrote notes would fail. Sessions already cascade (`V3`). Undo is only reachable from the CLI developer tool (no FFI entry point), so this is a correctness fix for the existing test `import_goodreads_undo`, not a product surface.
- **Alternatives considered**: a migration adding `ON DELETE CASCADE` to `notes` and `reviews`. That's two more table rebuilds for a developer-only path.

## R11: Performance (SC-004)

- **Decision**: Load the per-book existence sets once per import, before reading rows: books with a session date, books with publisher or read-count provenance, books with a review, and Goodreads note ids. This keeps per-row work to hash lookups plus the inserts the row needs. Measure a generated 5,000-row CSV for preview and commit against the pre-change baseline (an `#[ignore]` timing test plus the quickstart procedure).
- **Rationale**: The importer already preloads the Goodreads id map (`goodreads.rs:225-237`). The owner's library is up to about 5,000 books (`docs/release-alpha.md`, assumptions).
