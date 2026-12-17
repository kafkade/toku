# Implementation Plan: Lossless Goodreads import

**Branch**: Not used (Spec Kit's Git extension is not installed; see `AGENTS.md`) | **Date**: 2026-12-14 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/001-lossless-goodreads-import/spec.md` (accepted 2026-12-14, decisions D1 to D10)

**Status**: Accepted 2026-12-14. Implemented 2026-12-15 (merged in #331)

## Summary

Make the Goodreads importer keep Date Read, Date Added, My Review, Private Notes, Read Count, and Publisher (#293). Each valid Date Read becomes a finished reading session at 12:00 UTC that day with an unknown start (D2 A, D8 B). Date Added sets the book's date added (D4 A). Publisher and read count become new book fields with provenance (D5 A, D3 B). The review is stored as plain text without the Spoiler flag (D6 B, X), and Private Notes as a book note (D7 A). Books already in the library get a fill-only backfill: only missing items are added, user edits and deletions are respected, and a repeat import is a no-op (D1 B).

Everything is written in the existing single import transaction with sync ops, and the encodings keep the previous build working ([research R1](research.md#r1-how-an-unknown-start-is-stored-synced-and-backed-up-d2)). The app changes only where a missing start would break decoding, plus one preview line; displaying the new fields is #330 (D9).

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.92 (`Cargo.toml` `rust-version`); Swift 5 language mode (`SWIFT_VERSION` 5.0, TokuKit tools 5.10) / SwiftUI for the two app touch points

**Primary Dependencies**: `rusqlite` (bundled SQLite; SQLCipher feature in the app), `refinery` migrations, `csv`, `chrono`, `uuid` (existing features), `sha2` (already a workspace dependency; added to `toku-import`), `serde`/`serde_json`. No new crates.

**Storage**: SQLite library database; migration V26 (new `books` columns, `reading_sessions` rebuild); canonical backup format 2 (additive fields)

**Testing**: `cargo test` on the active package set; `toku-import/tests/sync_import.rs` two-device tests; `xcodebuild test` for the `Toku` scheme on macOS and the iOS Simulator

**Target Platform**: iOS 26 and macOS 26 apps via `toku-ffi`; the CLI developer tool builds in the non-gating job

**Project Type**: Rust core library crates plus a native SwiftUI app

**Performance Goals**: A 5,000-row preview and commit stay within 25% of today's time (SC-004)

**Constraints**: Offline (N-02); the logic lives in the Rust core (N-03); the previous build must keep syncing and restoring (FR-015, FR-017); everything is all-or-nothing per import

**Scale/Scope**: Up to about 5,000 books (`docs/release-alpha.md`). Rust changes are in `toku-core`, `toku-db`, `toku-import`, `toku-export`, and `toku-ffi`; Swift touches `ReadingSessionEntry`, book detail, reading views, and the Goodreads preview.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Principle | Check | Result |
| --- | --- | --- |
| I. AGENTS.md governs | Local-first, no social features (Spoiler dropped, reviews private), data ownership (export adds publisher and read count), import idempotency, user edits never overwritten, Rust core with Swift as glue | Pass |
| II. Product truth and scope | Traces to R-03, R-08, R-10 to R-13, N-02, N-03 and J2; #293 is in the Alpha milestone (D10); app display deferred to #330 | Pass |
| III. Approval gates | Spec accepted 2026-12-14; this plan awaits approval; implementation isn't authorized | Pass |
| IV. Evidence over claims | Every FR and SC has a named check below; the owner-device check is marked as needing the owner | Pass |
| V. Git and tracker boundaries | No Git writes; issue edits so far were authorized | Pass |
| VI. Specs are not releases | Implementation adds `Unreleased` changelog entries only | Pass |
| Conventions: migrations | V26 uses refinery and keeps existing data; the progress-link guard is tested | Pass |
| CI / merge gates | No workflow or job changes; app changes trigger the existing Apple jobs | Pass |

Post-design re-check (after Phase 1): still passes. The only extra scope is the two Swift touch points, which D2 requires (decoding) and FR-013 requires (preview line). Neither displays the new fields, so D9 holds.

## Project Structure

### Documentation (this feature)

```text
specs/001-lossless-goodreads-import/
├── spec.md
├── plan.md              # This file
├── research.md          # Phase 0
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1
├── contracts/
│   ├── sync-and-backup-encoding.md
│   └── import-report.md
├── checklists/requirements.md
└── tasks.md             # /speckit-tasks (not created yet)
```

### Source Code (repository root)

```text
crates/
├── toku-core/src/
│   ├── book.rs                 # Book.publisher, Book.read_count; ReadingSession.started_at: Option
│   ├── stats.rs                # skip unknown starts in avg days and reading speed
│   └── backup_schema.rs        # BookRow fields; ReadingSessionRow.start_unknown
├── toku-db/
│   ├── migrations/V26__lossless_goodreads.sql
│   └── src/
│       ├── repo.rs             # book projections/mapper/insert, book_op_fields, session insert/map/op fields
│       ├── reading.rs          # current_attempt prefers open sessions; optional start handling
│       ├── merge.rs            # BOOK_FIELDS + BOOK_INTEGER_FIELDS; session create honors start_unknown
│       ├── notes_reviews.rs    # new: insert note/review with sync op (import use only)
│       ├── backfill.rs         # notes and reviews
│       ├── library_io.rs, snapshot.rs, library_query.rs   # new fields and optional start
│       └── fixtures.rs         # optional start
├── toku-import/
│   ├── src/goodreads.rs        # column mapping, fill-only rules, report, warnings, undo
│   ├── src/goodreads_text.rs   # new: date parsing (R7) and review text conversion (R8)
│   ├── src/common.rs           # deterministic child ids (R4)
│   └── tests/fixtures/goodreads/export.csv   # extended
├── toku-export/src/            # BookExport, CSV columns, backup/restore mapping
└── toku-ffi/src/lib.rs         # session JSON with optional started_at
toku-apple/
├── TokuKit/Sources/TokuKit/Models/LibraryQuery.swift     # ReadingSessionEntry.startedAt: String?
├── App/Shared/BookDetailView.swift, ReadingViews.swift   # unknown start display
└── TokuKit/Sources/TokuKitUI/GoodreadsImportView.swift   # "already in your library" line
docs/
├── sync-mutation-matrix.md     # Goodreads rows
└── adr/018-imported-reading-history.md
```

Dormant `toku-web` formats session starts (`crates/toku-web/src/library_views.rs:481`); it gets the minimal change needed to compile in the non-gating job.

**Structure Decision**: The existing crate layout is kept, with two new modules (`toku-db/src/notes_reviews.rs`, `toku-import/src/goodreads_text.rs`) to keep `goodreads.rs` (1,558 lines) and `repo.rs` from growing further.

## Complexity Tracking

No constitution violations.

## Architecture decisions

- [ADR-018](../../docs/adr/018-imported-reading-history.md) (Proposed): unknown starts stored as null with a compatible wire and backup encoding, date-only values at 12:00 UTC, deterministic ids for imported child rows, and a marker requirement for any future session deletion. Accepted by the maintainer with this plan on 2026-12-14.

## Data, security, and recovery design *(mandatory)*

- **Migrations and compatibility**:
  - V26 adds `books.publisher` and `books.read_count` and rebuilds `reading_sessions` with a nullable start. Because foreign keys are already on when migrations run, it saves and restores `reading_progress.session_id` around the rebuild ([R2](research.md#r2-rebuilding-reading_sessions-without-losing-progress-links)).
  - Backup format stays 2, with additive fields; sync protocol and envelope versions are unchanged ([contract](contracts/sync-and-backup-encoding.md)).
  - No rollback migration: an older build opening a V26 database is the existing refinery "newer schema" case and isn't changed here (to confirm in tasks).
- **Failure and interruption handling**:
  - The import stays one immediate transaction. Cancel, error, crash, or preview rolls back books, sessions, notes, reviews, field fills, provenance, and sync ops together.
  - V26 runs inside refinery's migration handling. A failure before it commits leaves the V25 database as it was (to confirm: refinery's per-migration transaction, R2).
  - An older device receiving new ops applies them without error, so sync doesn't stall.
- **Security boundaries**:
  - Unchanged key handling. New data lives in the same database (SQLCipher when encryption is on, R-02) and syncs only inside encrypted envelopes (N-01).
  - Review and note text never enter logs, warnings, report samples, or error messages.
  - Nothing new crosses the FFI apart from the optional `started_at` in session JSON. The CSV stays on the device.
- **Unchanged guarantees**:
  - Books matched by Goodreads id or ISBN keep every existing value. Removed tags stay removed.
  - Yearly and monthly statistics for app-logged sessions are unchanged.
  - The previous build's backups restore unchanged.
  - Calibre and StoryGraph imports behave as before (StoryGraph sessions keep their starts).
  - The preview still equals a rolled-back commit.

## Verification *(mandatory)*

Covering checks before review are the commands in [quickstart.md](quickstart.md) sections 1 and 7. Test names below are the implemented ones (the importer's history tests live in `crates/toku-import/src/goodreads/history_tests.rs`).

| Criterion | Command or procedure | Result | Evidence |
| --- | --- | --- | --- |
| FR-001 | `toku-import` `goodreads::history_tests::date_read_becomes_a_finished_read_at_noon_utc_without_start` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-002 | `toku-ffi` `tests::goodreads_import_feeds_year_and_month_stats` (fixture through the C ABI; 2023 and 2024 finishes per month) | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-003 | `toku-import` `goodreads::history_tests::read_count_is_stored_and_adds_no_undated_reads` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-004 | `toku-import` `goodreads::history_tests::date_added_sets_created_at_and_sort_order`; `toku-db` `library_query::tests::date_added_sort_follows_imported_dates` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-005 | `toku-import` `goodreads::history_tests::publisher_is_stored_with_provenance` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-006 | `toku-import` `goodreads_text::tests::review_html_becomes_plain_text`; `toku-import` `goodreads::history_tests::review_is_stored_once_without_spoiler` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-007 | `toku-import` `goodreads::history_tests::private_notes_become_a_book_note` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-008 | `toku-import` `goodreads::history_tests::reviews_and_notes_never_appear_in_report_or_warnings`; diff review in T043 | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed. Review: no network crate or `toku-meta` use added to `toku-import`; no review or note text in any log, error, warning, or report field (only test strings matched) |
| FR-009 | `toku-import` `goodreads::tests::dry_run_matches_commit_and_writes_nothing` (unchanged) and `goodreads::history_tests::preview_of_a_fill_matches_its_commit` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-010 | `toku-import` `goodreads::tests::warnings_name_only_unreadable_dates` (replaced `warns_about_fields_that_are_not_imported`); `toku-ffi` `tests::goodreads_preview_reports_details_and_commit_matches` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-011 | `toku-import` `goodreads::history_tests::reimport_keeps_user_edits_and_same_day_reads`, `reimport_fills_book_fields_without_overriding_the_reader`, `reimport_adds_missing_review_and_note_but_never_one_the_reader_changed` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-012 | `toku-import` `goodreads::history_tests::reimport_fills_only_what_is_missing`, `third_import_changes_nothing`, `soft_deleted_books_are_not_backfilled` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-013 | `toku-import` `goodreads::history_tests::updated_counts_existing_books_that_gained_items`; UI `ImportUITests.testGoodreadsPreviewShowsUpdatedBooks` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed; macOS `xcodebuild test -only-testing:TokuUITests/ImportUITests` passed (4 tests); iOS 26.5 Simulator (`toku UI tests (iPhone 17 Pro)`) full `xcodebuild test`: passed (125 test cases; 7 opt-in performance tests skipped); unsigned iOS device build succeeded |
| FR-014 | `toku-import` `tests/sync_import.rs` `import_history_reaches_second_device` (ops in reverse order, then again) and `backfilled_history_reaches_second_device`; `toku-db` `tests/sync_relationships.rs` `sync_backfill_includes_notes_and_reviews` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-015 | `toku-export` `tests/backup_container.rs` `backup_round_trips_imported_history`, `format_2_reader_accepts_new_rows`; cross-version check against the previous build | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed. Previous build (`HEAD`, via `git archive`) parsed and restored the new `library.json`: 8 books, 6 sessions (start = finish), 3 reviews, 2 notes |
| FR-016 | `toku-export` `tests::json_and_csv_include_publisher_read_count_and_date_added` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| FR-017 | `toku-db` `merge::tests::previous_build_applies_new_ops`; cross-version check against the previous build | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed. Previous build applied all 67 ops of an import plus fill-only re-import of the fixture (Book Create/Update, Session, Review, Note, links): no errors, none waiting |
| FR-018 | Diff review in T043 | Passed | Date parsing, text conversion, and fill rules are only in `crates/toku-import/src/` (`goodreads_text.rs`, `goodreads/history.rs`); FFI passes JSON; Swift only displays |
| FR-019 | UI `ImportUITests.testImportedReadShowsWithoutStartDate` | Passed | macOS `xcodebuild test -only-testing:TokuUITests/ImportUITests` passed; the rest of the macOS UI suite (20 tests) and all macOS unit tests passed; iOS 26.5 Simulator (`toku UI tests (iPhone 17 Pro)`) full `xcodebuild test`: passed (125 test cases; 7 opt-in performance tests skipped); unsigned iOS device build succeeded |
| SC-001 | `toku-import` `goodreads::history_tests::fixture_round_trips_every_column` | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| SC-002 | FR-002 test | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| SC-003 | `toku-import` `goodreads::history_tests::third_import_changes_nothing` (library dump and `sync_ops` count identical) | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| SC-004 | `goodreads_5000_rows_timing` (ignored test) before and after, on the same machine | Passed (within 25%, close to the limit) | Apple M4 Pro, release, 3 runs each, 2026-12-14. Before: preview 4241–4317 ms, commit 4323–4492 ms, re-import 5 ms. After: preview 5169–5343 ms (+22%), commit 5349–5436 ms (+22%), re-import 31–33 ms. The generated file has a review and a note on every row and a read date on a third, so the import now writes about 11,700 more rows and their sync ops |
| SC-005 | FR-014 and FR-015 tests | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| SC-006 | FR-011 tests | Passed | cargo test (gating set) 2026-12-14: 663 passed, 0 failed |
| Migration | `toku-db` `tests/migration_v26.rs` `v26_keeps_sessions_and_progress_links` | Passed | Fails with all three links null when the save/restore is removed; passes with it |
| Current attempt | `toku-db` `reading::tests::backfilled_read_does_not_hide_open_attempt` | Passed | Fails with the old ordering; passes with it |
| Undo | `toku-import` `goodreads::tests::import_goodreads_undo` (with a review and a note) | Passed | Failed with a foreign-key error before T032; passes after |
| CI parity | `cargo fmt --all -- --check`; `cargo clippy` (gating set, `--all-targets`, `-D warnings`); `cargo test -p toku-db --features sqlcipher-vendored-openssl`; `cargo +1.92 check` (gating set); `cargo build -p toku-cli`; `cargo check -p toku-sync` | Passed | 2026-12-14; SQLCipher feature: 271 passed |
| Owner check | Quickstart section 8 on the owner's Mac | Passed | 2026-12-16, Debug Mac build of `main` (`7a1c871`, ad-hoc entitlements: no iCloud) on a throwaway `TOKU_DATA_DIR` library; the live library was not modified. The owner's full Goodreads export imported every row; finishes in the library matched the export's Date Read values for every year and month, and read-shelf rows without a date added none. Statistics in the app showed the current year's finishes and month; the Mac app shows only This Year and All Time, so 2024 and the other earlier years were checked with the same Rust stats engine (`toku stats --year`, on a scratch copy of the test library): finishes, finished pages, and books per month equal the export's. Second import: the preview reported every book already in the library; a committed re-import (CLI, scratch copy) imported 0, updated 0, skipped all, 0 errors, and left every table identical |

## Revisions

- 2026-12-14 (analysis remediation, requested by the maintainer): `data-model.md` gains a Field rules table naming each importer-written field as `Entity.field`; the CSV export also gains `date_added` (FR-016); tasks T020, T030, T034 to T037 cite the field rules; the Phase 2 dependencies add T004 → T008. No design change.
- 2026-12-14 (analysis remediation, requested by the maintainer): T004 states how V26 meets the migration convention; T018, T027, and T033 add the Read Count 0, whitespace-only and long-text, and `library_query` sort tests; T043 adds the FR-008 and FR-018 diff review; TV01 to TV03 name their files. No design change.
- 2026-12-14 (implementation; approved by the maintainer 2026-12-15). Differences from the plan found while implementing; none changes a decision or a contract:
  1. **Provenance from creates (bug found by T036's test).** Applying a Book Create locally recorded a `sync` provenance row for every key it carried, including a `null` `publisher` or `read_count` and, once whitelisted, `created_at`. With a device set up, the fill-only rule (no provenance row) would then never fill anything. `book_op_fields` now sends `publisher` and `read_count` only when set, and merge skips `created_at` as a field write in creates.
  2. **Fixture.** It stays at 8 rows, enriched in place: the Swift `ImportViewModelTests` and `import_fixture_file_all_edge_cases` assert 8. Future and odd-shaped dates are covered by inline test CSVs.
  3. **Code layout.** The fill and history logic is in a submodule, `crates/toku-import/src/goodreads/history.rs`, with its tests in `goodreads/history_tests.rs` (`goodreads::history_tests::…`), not in `goodreads.rs`.
  4. **Lookups (research R11).** Existing books are checked with per-row indexed queries instead of preloaded sets. SC-004 still passes (+22%).
  5. **Wider than planned.** Review text also decodes the HTML 4 Latin-1 named entities and common punctuation entities (the fixture has `&ouml;`). Relay snapshots carry `publisher` and `read_count` and use the same unknown-start encoding as backups. The import's finished screen also says how many books got missing details. The CLI summary's "Updated" wording now matches. `toku-import` uses the workspace's `serde_json` (no new crate).

## Approval

<!--
  Only the maintainer approves. Implementation needs its own explicit
  authorization, recorded as a separate row.
-->

| Date | Gate | Decision |
| --- | --- | --- |
| 2026-12-14 | Plan | Accepted, with ADR-018 and the two Swift touch points (optional session start display, preview `updated` line). Implementation not yet authorized. |
| 2026-12-14 | Implementation | Authorized by the maintainer (`/speckit-implement`). |
| 2026-12-15 | Plan revision | Implementation revision approved. |
