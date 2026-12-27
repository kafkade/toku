# Contract: the library check across the FFI

`toku_inspect_library(path, &out_json)` is part of `toku-ffi`'s C surface, decoded by TokuKit's `LibraryInspection` and
used by the Mac app's `LegacyLibraryMigrator` (R-14). This change keeps its shape and meaning. Only how the step is read
changes ([data model](../data-model.md#the-library-checks-reading)).

## Unchanged

- The function's name, arguments, status codes and ownership of `out_json`.
- The JSON keys and types: `is_toku_library` (bool), `schema_version` (int or null), `current_schema_version` (int),
  `integrity_problems` (array of strings), `foreign_key_violations` (int), `counts` (object of ints).
- It never changes, creates or migrates the file. A missing file is an error, as today.
- `current_schema_version` is 27.

## Meaning, before and after

| Library | `is_toku_library` | `schema_version` |
| --- | --- | --- |
| Made by an earlier build (`refinery` history at k, unmarked) | false (since 2026-12-26; was true) | null (was k) |
| Made by the new build, at step k | true | k |
| Written by a newer build (marked past 27) | true | the newer step, so the app sees it is ahead |
| A sync-server database (marked or carrying the relay's `refinery` history), another app's database, or a file with tables but no marks | false | null |

None of these is an error across the FFI; only a missing or unreadable file is, as today.

**Revised 2026-12-26**: the check no longer reads `refinery`'s history. The carry-over was removed on the maintainer's
order because no kafkade app has real-world data, so a library an earlier build made is refused when opened and is
reported here as not a toku library (`a_library_made_by_refinery_is_not_a_toku_library` in
`crates/toku-db/src/library_check.rs`). The `refinery`-made fixtures and the FFI test that read them are gone
([plan revision](../plan.md#2026-12-26-the-carry-over-removed)). The app's `LegacyLibraryMigrationTests` create their
fixture through the FFI, which marks it, so they are unaffected.

`MIN_MOVABLE_SCHEMA_VERSION` (10) and the Mac app's checks keep working without change: a beta library at step 10 or
later is accepted, and after it is opened `schema_version == current_schema_version`.

## Rust surface of `toku-db` and `toku-sync`

| Item | Change |
| --- | --- |
| `toku_db::LIBRARY_MIGRATIONS` | New. The `toku-library` set |
| `toku_sync::SYNC_SERVER_MIGRATIONS` | New. The `toku-sync-server` set |
| `toku_db::current_schema_version()` | Same signature; reads the set's last step |
| `DbError::Migration` | Wraps `kafkade_store::StoreError` instead of `refinery::Error` |
| `Database::open*` | Same signatures and behaviour, except the refusals in the [data model](../data-model.md#a-librarys-state-on-open). The carry-over was removed on 2026-12-26: an unmarked library made by an earlier build is refused unchanged |

Neither crate's public API exposes `refinery` afterwards, and no Swift code changes.
