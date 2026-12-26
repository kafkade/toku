# `refinery`-made fixtures

`refinery-v10.db` and `refinery-v27.db` are libraries at steps 10 and 27, written by the last build that migrated with `refinery` 0.10, before toku moved to kafkade-core's
migration runner (`specs/003-licence-migration-runner`, task T019). They hold made-up rows only.

Made on 2026-12-26 from `main` at `8d67427`, with the ignored test `make_refinery_fixtures` in
`crates/toku-db/src/database.rs`, run with `cargo test -p toku-db --lib -- --ignored make_refinery_fixtures`. That generator
was removed with `refinery`, so these files can't be made again; don't edit them.

The carry-over tests (`tests/migration_runner.rs`) and the library check's tests use them to prove that a library
made by an earlier build is carried over once and keeps its rows.
