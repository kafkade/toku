# `refinery`-made fixtures

`refinery-v10.db` is a sync-server database at step 10, written by the last build that migrated with `refinery` 0.10, before toku moved to kafkade-core's
migration runner (`specs/003-licence-migration-runner`, task T019). They hold made-up rows only.

Made on 2026-12-26 from `main` at `8d67427`, with the ignored test `make_refinery_fixtures` in
`crates/toku-sync/src/db.rs`, run with `cargo test -p toku-sync --lib -- --ignored make_refinery_fixtures`. That generator
was removed with `refinery`, so these files can't be made again; don't edit them.

The carry-over tests (`tests/migrations.rs`) use it to prove that a database made by an earlier
build is carried over once and keeps its rows, and toku-db's tests use it as another set's file.
