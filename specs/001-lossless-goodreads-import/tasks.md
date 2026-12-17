---

description: "Tasks for lossless Goodreads import (#293)"
---

# Tasks: Lossless Goodreads import

**Input**: Design documents from `specs/001-lossless-goodreads-import/` ([plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/](contracts/), [quickstart.md](quickstart.md))

**Prerequisites**: Spec accepted 2026-12-14; plan and ADR-018 accepted 2026-12-14. Implementation needs the maintainer's separate authorization (`AGENTS.md`, Spec-Driven Workflow).

**Tests**: Included. The plan's Verification table names a test for every FR and SC; write each test before its implementation and see it fail.

**Organization**: Tasks are grouped by user story (US1 to US5 from spec.md) so each story can be implemented and tested on its own once Phase 2 is done.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies on incomplete tasks)
- **[Story]**: Which user story this task belongs to (US1 to US5)
- Paths are relative to the repository root

## Path Conventions

Rust crates in `crates/<crate>/src/` with unit tests in the same file (`#[cfg(test)] mod tests`) and integration tests in `crates/<crate>/tests/`; migrations in `crates/toku-db/migrations/`; the app in `toku-apple/` (TokuKit package, `App/Shared`, UI tests in `toku-apple/Tests/TokuUITests/`). Gating commands are in [quickstart.md](quickstart.md) section 1.

## Phase 1: Setup (Shared Infrastructure)

**Purpose**: dependencies, fixture, and the performance baseline, which must be measured before any behavior changes.

- [X] T001 Add `sha2.workspace = true` to `crates/toku-import/Cargo.toml` (research R4; already a workspace dependency, so no new crate in `Cargo.lock`) (verified: `cargo test -p toku-import` passed; Cargo.lock gains only the dependency entry, no new crate)
- [X] T002 [P] Extend `crates/toku-import/tests/fixtures/goodreads/export.csv` with invented rows: Private Notes text, a My Review with `<br/>`, `<br>`, an entity and a tag, a Spoiler value of `true`, Read Count 3 with one Date Read, an unreadable Date Read (`2024-03-15`), a future Date Read, and an empty Publisher; keep the existing *Untitled Manuscript* row (one column short) unchanged as the malformed-row case (verified: `cargo test -p toku-import` passed. Deviation: kept 8 rows, because `ImportViewModelTests.swift` and `import_fixture_file_all_edge_cases` assert 8; enriched Dune (Spoiler, Private Notes), Gödel's Proof (HTML review, Read Count 3), Neuromancer (unreadable Date Added `2024-02-20`); future-date and other-shape cases use inline CSVs in unit tests)
- [X] T003 [P] Add the ignored timing test `goodreads_5000_rows_timing` in `crates/toku-import/tests/perf_goodreads.rs` (generates a 5,000-row CSV with dates, reviews, and notes in a temp dir; times preview and commit into an empty library and a re-import into the result); run it on the unchanged code with `cargo test -p toku-import --release goodreads_5000_rows_timing -- --ignored --nocapture` and record the baseline in the plan's SC-004 Evidence cell (verified: baseline recorded in plan SC-004)

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: schema, model, sync, and backup encodings that every story builds on. After this phase the import behaves as today, and the gating suite passes.

**⚠️ CRITICAL**: No user story work can begin until this phase is complete.

- [X] T004 Write migration `crates/toku-db/migrations/V26__lossless_goodreads.sql` for `data-model.md` Book.publisher, Book.read_count, and ReadingSession.started_at (Migration V26 table); save `reading_progress (id, session_id)` to a temporary table before rebuilding `reading_sessions` and restore it after the rename (research R2); recreate `idx_reading_sessions_book`. Like V13 and V14, the `ADD COLUMN` statements and the rebuild can't be re-run; refinery applies each migration once, which is how this repository meets AGENTS.md's "Migrations are idempotent" (state this in the migration's header comment) (verified: `cargo test -p toku-db --test migration_v26` passed)
- [X] T005 Add the test `v26_keeps_sessions_and_progress_links` in `crates/toku-db/tests/migration_v26.rs` (build a V25 database with sessions and linked progress via `refinery` target version, migrate, assert every row and link survive); in the same task, confirm whether refinery wraps each migration in a transaction and what an older build does when it opens a V26 database, and record both answers in research R2 under "To verify in implementation" (verified: passes; fails with all links null when the save/restore is removed; refinery findings recorded in research R2)
- [X] T006 Change `crates/toku-core/src/book.rs`: add `data-model.md` Book.publisher and Book.read_count, and make `data-model.md` ReadingSession.started_at an `Option` (`ReadingSession::new` keeps `Some(now)`); fix every compile error in `toku-core` (verified: `cargo test -p toku-core` passed (187); `Book` fields carry `#[serde(default)]`)
- [X] T007 In `crates/toku-core/src/stats.rs`, make average days to finish and reading speed skip sessions without a start; add a unit test `unknown_start_is_skipped_by_duration_stats` beside the existing stats tests (verified: `unknown_start_is_skipped_by_duration_stats` passed)
- [X] T008 In `crates/toku-db/src/repo.rs`, read and write `books.publisher` and `books.read_count` in the book insert, every book projection, and `row_to_book`; make the session insert, row mapper, and session Create op fields handle an optional start using the encoding in `contracts/sync-and-backup-encoding.md` (finish instant plus `start_unknown: true`); add `publisher` and `read_count` to `book_op_fields` (verified: `cargo test -p toku-db` passed; helper `wire_start` encodes the unknown start)
- [X] T009 [P] Update the other `toku-db` readers for the new columns and optional start: `crates/toku-db/src/library_query.rs` (book detail), `crates/toku-db/src/add_book.rs`, `crates/toku-db/src/edit_book.rs` (compile only; no new editable fields), and `crates/toku-db/src/fixtures.rs` (verified: `cargo test -p toku-db` passed; `edit_book.rs` needed no change; `SessionEntry.started_at` is now `Option<String>`)
- [X] T010 In `crates/toku-db/src/merge.rs`, add `publisher`, `read_count`, and `created_at` to `BOOK_FIELDS` and `read_count` to `BOOK_INTEGER_FIELDS`, insert `publisher` and `read_count` in `merge_book_create`, and make `merge_session_create` store `NULL` when `start_unknown` is true; add the test `previous_build_applies_new_ops` in the same file (FR-017: apply the new Book Create/Update and Session Create fields under a copy of the previous `BOOK_FIELDS` whitelist and the previous required-start parsing, and assert each applies without error) (verified: `previous_build_applies_new_ops` passed; `created_at` is skipped in the create loop so creates don't gain a `created_at` revision)
- [X] T011 In `crates/toku-db/src/reading.rs`, make `current_attempt` return the newest open session if any, otherwise the newest session (research R5), and handle a missing start in the finish clamps (`:139-159`) and progress linking (`:385-388`, `:474-481`); add the test `backfilled_read_does_not_hide_open_attempt` (verified: `backfilled_read_does_not_hide_open_attempt` passed, and fails with the old ordering; `OPEN_ATTEMPT_PROGRESS_SQL` uses the same ordering)
- [X] T012 [P] Update backup and snapshot rows: `crates/toku-core/src/backup_schema.rs` (`data-model.md` BookRow.publisher, BookRow.read_count, ReadingSessionRow.start_unknown), `crates/toku-db/src/library_io.rs`, `crates/toku-db/src/snapshot.rs`, `crates/toku-export/src/backup.rs`, and `crates/toku-export/src/restore.rs`, following `contracts/sync-and-backup-encoding.md`; keep `BACKUP_FORMAT_VERSION` at 2 (verified: gating tests passed; rows omit the new fields when empty; snapshots (relay seeding) use the same encoding; restore's merge mode applies `publisher`, `read_count`, `created_at` provenance)
- [X] T013 [P] In `crates/toku-ffi/src/lib.rs`, emit session `started_at` as `null` when unknown in the book detail JSON; extend the existing detail test to cover a session without a start (verified: `book_detail_session_without_start_has_null_started_at` passed)
- [X] T014 [P] In `toku-apple/TokuKit/Sources/TokuKit/Models/LibraryQuery.swift`, make `ReadingSessionEntry.startedAt` a `String?`; in `toku-apple/App/Shared/BookDetailView.swift` show a session without a start as "Read – <finish day>" and return `nil` from `days(_:)`; in `toku-apple/App/Shared/ReadingViews.swift` handle a `nil` start in `startDay` (verified: macOS app `xcodebuild build` succeeded with the new XCFramework)
- [X] T015 [P] Fix the dormant `crates/toku-web/src/library_views.rs` (`:481`) for an optional start, and check the non-gating build with `cargo build -p toku-cli -p toku-web` (verified: `cargo build -p toku-cli -p toku-web` succeeded; only `toku-web` needed a change)
- [X] T016 [P] Add deterministic child ids (research R4) as `goodreads_child_id(book_id, kind, date)` in `crates/toku-import/src/common.rs`, with a unit test that ids are stable, differ by kind and date, and are version-8 UUIDs (verified: `goodreads_child_ids_are_stable_and_distinct` passed)
- [X] T017 [P] Create `crates/toku-import/src/goodreads_text.rs` with `parse_goodreads_date` (research R7: `YYYY/MM/DD` only, real date, not after a given instant, 12:00 UTC) and `review_to_text` (research R8); register it in `crates/toku-import/src/lib.rs`; unit tests `goodreads_date_is_noon_utc_and_rejects_other_shapes` and `review_html_becomes_plain_text` (br variants, entities, tags, blank-line collapse, empty result) (verified: `goodreads_date_is_noon_utc_and_rejects_other_shapes` and `review_html_becomes_plain_text` passed. Addition: Latin-1 and common punctuation named entities are decoded (the fixture uses `&ouml;`); a future date is judged by calendar day)

**Checkpoint**: `cargo test` on the active package set (quickstart section 1) passes, and the Goodreads import tests still pass unchanged.

---

## Phase 3: User Story 1 - Years of reading history arrive with the import (Priority: P1) 🎯 MVP

**Goal**: Date Read becomes a finished read that statistics count.

**Independent Test**: Import a row with Date Read 2024/03/15 into an empty library: one finished read on that day with no start, counted in March 2024 statistics.

### Tests for User Story 1

- [X] T018 [P] [US1] In `crates/toku-import/src/goodreads.rs` tests, add `date_read_becomes_a_finished_read_at_noon_utc_without_start` (FR-001; also: the "currently-reading" shelf keeps its status and gets no open attempt; "read" without Date Read gets no session; Read Count 0 with a Date Read still gets one session; an unreadable or future date gets no session and is counted in "Date Read on N books couldn't be read") (verified: `goodreads::history_tests::date_read_becomes_a_finished_read_at_noon_utc_without_start` passed; tests live in `crates/toku-import/src/goodreads/history_tests.rs`)
- [X] T019 [P] [US1] In `crates/toku-ffi/src/lib.rs` tests, add `goodreads_import_feeds_year_and_month_stats` (FR-002, SC-002: import the fixture, then compare `toku_get_stats` for 2023 and 2024 with the fixture's valid Date Read rows per month) (verified: `goodreads_import_feeds_year_and_month_stats` passed (2024: Jan, Mar, Apr, Jun, Aug; 2023: Dec))

### Implementation for User Story 1

- [X] T020 [US1] In `crates/toku-import/src/goodreads.rs`, for new books, create one finished session per valid Date Read per `data-model.md` ReadingSession.started_at, ReadingSession.finished_at, ReadingSession.created_at, and ReadingSession.start_page/end_page/rating/notes (Field rules), deterministic id `goodreads_child_id(book, "read", date)`, through the repository's session insert so the Session Create op is emitted; count unreadable dates; remove the "Date Read … isn't imported yet" warning (verified: history logic in `crates/toku-import/src/goodreads/history.rs`; `cargo test -p toku-import` passed)
- [X] T021 [US1] Add the UI test `testImportedReadShowsWithoutStartDate` in `toku-apple/Tests/TokuUITests/` (import a one-row CSV via the `TOKU_IMPORT_CSV` hook, open the book, assert "Read – <finish day>"); run on macOS and on an iOS simulator no other project is using (verified: passed on macOS and on the iOS 26.5 Simulator (a toku-only simulator))

**Checkpoint**: US1 tests pass; statistics for the fixture years match.

---

## Phase 4: User Story 2 - Re-import fills in what an earlier import left behind (Priority: P1)

**Goal**: The fill-only backfill path for books already in the library (D1 B), with finished reads as the first filled item; US3 and US4 add their items to it.

**Independent Test**: Import with the pre-change behavior (no sessions), edit a title, re-import: missing reads are added, the title is unchanged, a third import changes nothing.

### Tests for User Story 2

- [X] T022 [P] [US2] In `crates/toku-import/src/goodreads.rs` tests, add `reimport_fills_only_what_is_missing` (book matched by Goodreads id and one linked by ISBN gain their read), `reimport_keeps_user_edits_and_same_day_reads` (FR-011: title and tags unchanged, a same-day session logged in toku prevents a duplicate), `soft_deleted_books_are_not_backfilled`, `third_import_changes_nothing` (SC-003: library dump and `sync_ops` count identical), and `updated_counts_existing_books_that_gained_items` (FR-013) (verified: 5 tests passed in `goodreads/history_tests.rs`)
- [X] T023 [P] [US2] Extend `dry_run_matches_commit_and_writes_nothing` in `crates/toku-import/src/goodreads.rs` to cover a library with already-imported books: same `updated`, samples, and warnings, and no sessions or sync ops written (FR-009) (verified: `preview_of_a_fill_matches_its_commit` passed (a new test beside the existing dry-run test, which still passes))

### Implementation for User Story 2

- [X] T024 [US2] In `crates/toku-import/src/goodreads.rs`, replace "skip untouched" for rows matched by Goodreads id (`:340-355`) and for rows linked by ISBN (`:384-410`) with the fill-only path (research R3), skipping soft-deleted books; preload the existence sets once per import (research R11); add a missing finished read when no session ends that UTC day; count the row in `updated`/`updated_samples` when anything was added, otherwise in `skipped` (`contracts/import-report.md`) (verified: `cargo test -p toku-import` passed. Per-row indexed lookups instead of preloaded sets (research R11); performance is checked in T042. `ImportReport::matched` counts updated vs skipped; CLI summary wording updated)
- [X] T025 [US2] In `toku-apple/TokuKit/Sources/TokuKitUI/GoodreadsImportView.swift`, show one preview line when `updated` > 0 ("N books already in your library get missing details"); add the UI test `testGoodreadsPreviewShowsUpdatedBooks` in `toku-apple/Tests/TokuUITests/` (verified: `testGoodreadsPreviewShowsUpdatedBooks` passed on macOS and iOS; the finished screen also reports the count (plan revision item 5))
- [X] T026 [US2] In `crates/toku-import/tests/sync_import.rs`, add `backfilled_history_reaches_second_device` (re-import on device A adds reads; B converges after applying A's ops in shuffled order) (verified: `backfilled_history_reaches_second_device` passed)

**Checkpoint**: US1 and US2 pass; re-importing the owner's earlier library would add reads without touching edits.

---

## Phase 5: User Story 3 - Reviews and private notes stay with the book, privately (Priority: P2)

**Goal**: My Review becomes the book's review (plain text, no Spoiler); Private Notes becomes a book note; both sync and back up.

**Independent Test**: Import a row with a `<br/>` review and Private Notes: both stored as plain text, present after backup and restore.

### Tests for User Story 3

- [X] T027 [P] [US3] In `crates/toku-import/src/goodreads.rs` tests, add `review_is_stored_once_without_spoiler` (FR-006), `private_notes_become_a_book_note` (FR-007), `reviews_and_notes_never_appear_in_report_or_warnings` (FR-008), `whitespace_only_notes_and_empty_reviews_store_nothing`, `long_reviews_and_notes_are_stored_in_full` (100 KB each), and fill-only cases: a review deleted in toku and an edited imported note are not re-added (verified: 6 tests passed in `goodreads/history_tests.rs`)
- [X] T028 [P] [US3] In `crates/toku-db/src/backfill.rs` tests, add `sync_backfill_includes_notes_and_reviews` (verified: `sync_backfill_includes_notes_and_reviews` (in `crates/toku-db/tests/sync_relationships.rs`) passed)

### Implementation for User Story 3

- [X] T029 [US3] Create `crates/toku-db/src/notes_reviews.rs` with `insert_note`, `insert_review` (each emitting its Create op with the existing field shape), `book_has_review` (live or tombstoned), and `note_exists` (by id, live or tombstoned); register it in `crates/toku-db/src/lib.rs` (verified: exported from `toku_db`; `cargo test -p toku-db` passed)
- [X] T030 [US3] In `crates/toku-import/src/goodreads.rs`, store My Review per `data-model.md` Review.content, Review.rating, Review.created_at, Review.updated_at, and Private Notes per `data-model.md` Note.content, Note.created_at, Note.updated_at (Field rules) for new books and, under the fill-only rules, for existing ones, with deterministic ids; don't read the Spoiler column; remove the "My Review" and "Private Notes … isn't imported yet" warnings (verified: US3 tests passed)
- [X] T031 [US3] In `crates/toku-db/src/backfill.rs`, emit Create ops for live notes and reviews on enrollment, tracked like the other entities (verified: `BackfillCounts` gains `notes` and `reviews`; deleted rows and rows of deleted books are skipped)
- [X] T032 [US3] In `undo_import` (`crates/toku-import/src/goodreads.rs:604-623`), delete the notes and reviews of the books being removed first (research R10); extend `import_goodreads_undo` with a note and a review (verified: `import_goodreads_undo` failed with a foreign-key error before the fix and passes after, with a review and a note)

**Checkpoint**: US3 tests pass.

---

## Phase 6: User Story 4 - Publisher and date added match Goodreads (Priority: P2)

**Goal**: Publisher and read count as book fields with provenance; Date Added as the book's date added.

**Independent Test**: Import rows with Date Added 2022/06/15 and 2024/02/20: Date Added sort (newest first) lists the 2024 book first; each shows its publisher with Goodreads as the source.

### Tests for User Story 4

- [X] T033 [P] [US4] In `crates/toku-import/src/goodreads.rs` tests, add `publisher_is_stored_with_provenance` (FR-005), `read_count_is_stored_and_adds_no_undated_reads` (FR-003), `date_added_sets_created_at_and_sort_order` (FR-004, including a missing Date Added keeping the import time), and, in `crates/toku-db/src/library_query.rs` tests, `date_added_sort_follows_imported_dates`; fill-only cases: a publisher the user cleared stays empty, Date Added is filled only for books a Goodreads import created and only when earlier (verified: 4 importer tests in `goodreads/history_tests.rs` and `library_query::tests::date_added_sort_follows_imported_dates` passed)
- [X] T034 [P] [US4] In `crates/toku-export/src/lib.rs` tests, add `json_and_csv_include_publisher_read_count_and_date_added` (FR-016: CSV gains `date_added`; JSON already carries `created_at`) (verified: `tests::json_and_csv_include_publisher_read_count_and_date_added` failed before T037 and passes after)

### Implementation for User Story 4

- [X] T035 [US4] In `crates/toku-import/src/goodreads.rs`, for new books set `data-model.md` Book.publisher (trimmed, empty means none), Book.read_count (only when ≥ 1), and `data-model.md` Book.created_at (Field rules), with `goodreads_import` provenance for each; remove the "Publisher", "Read Count", and "Date Added … isn't imported yet" warnings (verified: US4 tests passed)
- [X] T036 [US4] In the fill-only path in `crates/toku-import/src/goodreads.rs`, fill `data-model.md` Book.publisher, Book.read_count, and Book.created_at per research R3 and the Field rules, writing provenance and emitting one Book Update op per book with the filled fields (verified: `reimport_fills_book_fields_without_overriding_the_reader` passed. Found and fixed: a Book Create applied locally recorded `sync` provenance for null `publisher`/`read_count` and for `created_at`, which would block every fill once a device exists; `book_op_fields` now omits unset fields and merge skips `created_at` in creates)
- [X] T037 [P] [US4] In `crates/toku-export/src/lib.rs` and `crates/toku-export/src/csv_export.rs`, add `publisher` and `read_count` to `BookExport`, and `publisher`, `read_count`, and `date_added` (from `created_at`) to the CSV columns (verified: `cargo test -p toku-export` passed; CSV columns appended (`publisher`, `read_count`, `date_added`) so existing positions don't move)

**Checkpoint**: US4 tests pass.

---

## Phase 7: User Story 5 - Imported history syncs and survives backup (Priority: P2)

**Goal**: Prove end to end that everything US1 to US4 write reaches a second device and survives a backup, including on the previous build.

**Independent Test**: Import the fixture on device A; B matches after sync; a backup restores every field.

- [X] T038 [P] [US5] In `crates/toku-import/tests/sync_import.rs`, add `import_history_reaches_second_device` (fixture on A; B applies A's ops in shuffled order and duplicated; sessions without start, reviews, notes, publisher, read count, and date added match) (FR-014, SC-005) (verified: `import_history_reaches_second_device` passed (ops applied in reverse order, then all again))
- [X] T039 [P] [US5] In `crates/toku-export/src/backup.rs` tests, add `backup_round_trips_imported_history` and `format_2_reader_accepts_new_rows` (deserialize a new backup with copies of the previous `BookRow` and `ReadingSessionRow` definitions; unknown start reads as start = finish) (FR-015) (verified: `backup_round_trips_imported_history` and `format_2_reader_accepts_new_rows` passed, in `crates/toku-export/tests/backup_container.rs` beside the other backup tests)
- [X] T040 [US5] Update the Goodreads rows in `docs/sync-mutation-matrix.md` (new book: Session, Review, and Note Creates and the new Book Create fields; existing book: fill-only Book Update, Session, Review, and Note Creates) with the test that covers each row (verified: markdownlint passed)

**Checkpoint**: All stories pass; SC-005 is demonstrated.

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T041 Add `fixture_round_trips_every_column` (SC-001) and `warnings_name_only_unreadable_dates` (FR-010, replacing `warns_about_fields_that_are_not_imported`) in `crates/toku-import/src/goodreads.rs` tests (verified: `fixture_round_trips_every_column` and `warnings_name_only_unreadable_dates` passed (the malformed *Untitled Manuscript* row keeps its Private Notes cell, `0`))
- [X] T042 Re-run `goodreads_5000_rows_timing` in `crates/toku-import/tests/perf_goodreads.rs` on the same machine as T003 and record both numbers in the plan's SC-004 Evidence; if over 25%, propose a plan revision rather than changing the design (verified: preview +22%, commit +22% (plan SC-004 row))
- [X] T043 Run the full checks in `quickstart.md` sections 1 to 5 and 7 (gating Rust suite, SQLCipher feature, `cargo build -p toku-cli -p toku-web`, macOS and iOS `xcodebuild test`), checking `ps` for other projects' UI runs first; then review the diff for FR-008 (no new network calls or dependencies on `toku-meta` in `toku-import`, and no review or note text in logs, errors, or report samples) and FR-018 (date parsing, text conversion, and fill rules only in `crates/toku-import/src/`; FFI and Swift only pass data), and record the result in the plan's FR-008 and FR-018 rows (verified: gating Rust suite 663 passed; clippy and fmt clean; SQLCipher feature 271 passed; MSRV 1.92 check passed; `toku-cli` build and `toku-sync` check passed; macOS full `xcodebuild test` passed (first UI attempt timed out enabling automation mode; rerun passed); iOS full suite passed; iOS device build passed; FR-008/FR-018 review recorded in the plan; cross-version check against the previous build passed)
- [X] T044 Owner check (`quickstart.md` section 8) on the owner's Mac with a test library (verified: throwaway library, live library untouched; finishes match the export's Date Read per year and month (app for the current year, stats engine for earlier years); re-import changed nothing (plan Owner check row))

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**: none. T003's baseline must run before any Phase 2 change lands.
- **Foundational (Phase 2)**: after Setup; blocks every story. T004 → T005, T008; T006 → T007, T008; T008 → T009, T010, T011, T012, T013; T013 → T014; T006 → T015. T016 and T017 only need T001.
- **US1 (Phase 3)**: after Phase 2.
- **US2 (Phase 4)**: after US1 (it fills finished reads, which US1 creates).
- **US3 (Phase 5)** and **US4 (Phase 6)**: after Phase 2 for new-book behavior; their fill-only tasks (T030, T036) after T024.
- **US5 (Phase 7)**: after US1, US3, and US4.
- **Polish (Phase 8)**: after all stories.

### User Story Dependencies

- US1: independent after Phase 2 (MVP).
- US2: depends on US1.
- US3, US4: independent of each other and of US1 for new books; both extend US2's fill-only path.
- US5: verifies US1, US3, and US4 together.

### Within Each User Story

- Tests first, and see them fail.
- Storage (`toku-db`) before importer mapping (`toku-import`), before app or docs.
- `goodreads.rs` tasks within a story run in order (same file).

### Parallel Opportunities

- Setup: T002 and T003.
- Foundational: after T008, T009, T012, T013, T015, T016, and T017 touch different files; T014 after T013.
- US1: T018 and T019. US2: T022 and T023. US3: T027 and T028. US4: T033, T034, and T037. US5: T038 and T039.
- US3 and US4 can proceed in parallel except where both edit `crates/toku-import/src/goodreads.rs` (T030, T035, T036), which must be serialized.

---

## Parallel Example: User Story 1

```bash
# Tests for US1, together (different files):
Task: "T018 date_read_becomes_a_finished_read_at_noon_utc_without_start in crates/toku-import/src/goodreads.rs"
Task: "T019 goodreads_import_feeds_year_and_month_stats in crates/toku-ffi/src/lib.rs"
```

## Parallel Example: Foundational

```bash
# After T008:
Task: "T012 backup and snapshot rows in toku-core/toku-db/toku-export"
Task: "T013 optional started_at in crates/toku-ffi/src/lib.rs"
Task: "T016 goodreads_child_id in crates/toku-import/src/common.rs"
Task: "T017 goodreads_text.rs date parsing and review text"
```

---

## Implementation Strategy

### MVP First (User Story 1 Only)

1. Phase 1 (with the T003 baseline) and Phase 2.
2. Phase 3 (US1): fresh imports bring read dates and statistics.
3. Stop and validate: US1 tests and the quickstart section 1 suite.

### Incremental Delivery

1. US1: read history on a fresh import.
2. US2: the owner's existing library gains its history (the alpha's main value).
3. US3 and US4: reviews, notes, publisher, read count, date added.
4. US5 and Polish: two-device and backup proof, performance, owner check.

Each increment can be one PR; the changelog's Unreleased section gets an entry per PR.

---

## Notes

- [P] tasks = different files, no dependencies
- [Story] label maps task to specific user story for traceability
- Each user story should be independently completable and testable
- Verify tests fail before implementing
- Don't commit: the maintainer reviews and commits (`AGENTS.md`, Git Policy)
- Stop at any checkpoint to validate story independently
- Avoid: vague tasks, same file conflicts, cross-story dependencies that break independence

## Completion rules

- Tick a task only after its check passes, and note the evidence on the task
  line, for example `- [x] T012 … (verified: cargo test -p core passed)`.
- If the implementation contradicts the plan, stop and propose a revision for
  the plan's "Revisions" section instead of changing the design silently.
- Follow the repository's Git policy; don't commit unless `AGENTS.md` allows
  it.

## Phase 9: Verification and documentation

- [X] TV01 Fill the Verification table in `specs/001-lossless-goodreads-import/plan.md` with each command, result, and evidence (verified: plan Verification table filled)
- [X] TV02 Update directly related documentation (`docs/sync-mutation-matrix.md` if T040 missed anything, `README.md` import feature notes) and the `## [Unreleased]` section of `CHANGELOG.md` (verified: `CHANGELOG.md` Unreleased entry, `toku-apple/README.md` Goodreads import section, `docs/sync-mutation-matrix.md` (T040); `README.md` needed no change)
- [X] TV03 Update `docs/release-alpha.md` or the #293 acceptance checklist only as far as the evidence supports (issue edits need the maintainer's go-ahead) (verified: #293 checklist ticked 2026-12-15 with the maintainer's go-ahead, citing the passing tests; `docs/release-alpha.md` needs no change)
