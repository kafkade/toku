# Quickstart: validate lossless Goodreads import

Validation guide for [plan.md](plan.md). It covers what to run, not how to build it. Test names are planned in the plan's Verification table and may be refined by tasks.

## Prerequisites

- Rust toolchain at the workspace MSRV (1.92) or newer.
- For app checks: Xcode with the iOS 26 / macOS 26 SDKs, XcodeGen, and the TokuFFI XCFramework, built as in `.github/workflows/validate.yml` (jobs *Apple app (macOS)* and *Apple app (iOS)*).
- Before UI tests, check `ps` for other projects' `xcodebuild` UI runs, and run toku's iOS UI tests on a simulator no other project is using.

## 1. Core checks (gating set)

```sh
cargo fmt --all --check
cargo clippy -p toku-core -p toku-db -p toku-import -p toku-meta -p toku-export -p toku-sync-client -p toku-ffi -- -D warnings
cargo test -p toku-core -p toku-db -p toku-import -p toku-meta -p toku-export -p toku-sync-client -p toku-ffi
cargo test -p toku-db --features sqlcipher-vendored-openssl
```

Expected: all pass. The new tests named in the plan are part of these runs.

## 2. Fixture round-trip (SC-001, SC-002)

Run the fixture test in `toku-import`:

```sh
cargo test -p toku-import goodreads::history_tests::fixture_round_trips_every_column
```

Expected for `crates/toku-import/tests/fixtures/goodreads/export.csv` (enriched in place with Private Notes, an HTML review, a Spoiler value, Read Count 3, and an unreadable Date Added; still 8 rows):

- Every row with a valid Date Read has exactly one finished session that day at 12:00 UTC, with no start.
- Publisher, read count (≥ 1), Date Added, review (plain text), and note match the CSV.
- The only warning is "Date Added on 1 book couldn't be read".

## 3. Re-import (SC-003, SC-006)

```sh
cargo test -p toku-import goodreads::history_tests::reimport_fills_only_what_is_missing
cargo test -p toku-import goodreads::history_tests::third_import_changes_nothing
```

Expected: the second import adds only what was missing and leaves user edits; the third reports `updated = 0` and emits no sync ops.

## 4. Two devices and backup (SC-005)

```sh
cargo test -p toku-import --test sync_import
cargo test -p toku-export --test backup_container
cargo test -p toku-db --test sync_relationships sync_backfill_includes_notes_and_reviews
```

Expected: device B matches device A after applying A's ops in shuffled order; a backup restores every imported field; a library enrolled after the import seeds notes and reviews.

## 5. Previous-build compatibility (FR-015, FR-017)

```sh
cargo test -p toku-db merge::tests::previous_build_applies_new_ops
cargo test -p toku-export --test backup_container format_2_reader_accepts_new_rows
```

These tests replay the new op fields and backup rows against the previous build's rules (the field whitelist and required-start parsing as of `main` before this change). For a full check, extract the previous build with `git archive <commit> | tar -x -C <dir>` (no Git writes), have this build write an import's ops and `LibraryIo` export to JSON, and in the previous tree apply every op with `SyncRepository::apply_remote_op` and restore the export with `LibraryIo::restore_library`; all must succeed (done 2026-12-14, see the plan's FR-015 and FR-017 rows).

## 6. Performance (SC-004)

```sh
cargo test -p toku-import --release goodreads_5000_rows_timing -- --ignored --nocapture
```

Run it once on `main` before the change and once after, on the same machine. Expected: preview and commit times after the change are at most 25% higher than before.

## 7. App (FR-019 and the session-start display)

Run the macOS and iOS test jobs' `xcodebuild ... test` commands from `validate.yml`. Expected: book detail shows an imported read as "Read – <finish date>" with no start, and the Goodreads preview shows the "already in your library" line when books gained details.

## 8. Owner check (manual, on the owner's devices)

Import the owner's real Goodreads export into a test library (never the live library) on the Mac. Confirm 2024 statistics count the Goodreads finishes, and that a second import changes nothing. Record the result in the plan without any personal data.
