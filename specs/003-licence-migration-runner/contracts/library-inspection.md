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
| Made by an earlier build (`refinery` history at k), not yet opened by the new build | true, as today | k, as today |
| Made or carried over by the new build, at step k | true | k |
| Written by a newer build (marked past 27) | true | the newer step, so the app sees it is ahead |
| A sync-server database (marked or carrying the relay's `refinery` history), another app's database, or a file with tables but no marks or valid history | false | null |

None of these is an error across the FFI; only a missing or unreadable file is, as today. The test that proves the
first row uses a library that `refinery` really made: a fixture written by the build before this change and committed
with its provenance (`crates/toku-db/tests/fixtures/refinery-v10.db`), passed to `toku_inspect_library` in
`crates/toku-ffi`'s tests. The app's `LegacyLibraryMigrationTests` create their fixture through the FFI, which marks it
once this change lands, so they no longer cover this row.

`MIN_MOVABLE_SCHEMA_VERSION` (10) and the Mac app's checks keep working without change: a beta library at step 10 or
later is accepted, and after it is opened `schema_version == current_schema_version`.

## Rust surface of `toku-db` and `toku-sync`

| Item | Change |
| --- | --- |
| `toku_db::LIBRARY_MIGRATIONS` | New. The `toku-library` set |
| `toku_sync::SYNC_SERVER_MIGRATIONS` | New. The `toku-sync-server` set |
| `toku_db::current_schema_version()` | Same signature; reads the set's last step |
| `DbError::Migration` | Wraps `kafkade_store::StoreError` instead of `refinery::Error` |
| `Database::open*` | Same signatures and behaviour, except the carry-over and the refusals in the [data model](../data-model.md#a-librarys-state-on-open) |

Neither crate's public API exposes `refinery` afterwards, and no Swift code changes.
