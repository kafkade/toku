---

description: "Tasks for the common licence, then kafkade-core's migration runner"
---

# Tasks: The common licence, then kafkade-core's migration runner

**Input**: Design documents from `specs/003-licence-migration-runner/` ([plan.md](plan.md), [spec.md](spec.md),
[research.md](research.md), [data-model.md](data-model.md), [contracts/](contracts/), [quickstart.md](quickstart.md))

**Prerequisites**: Spec accepted 2026-12-26 (D1 A, D2 A); plan accepted 2026-12-26 (P1 A, P2 A, P3 A); the plan's review revisions and P4 (A) accepted 2026-12-26. Implementation
needs the maintainer's separate authorization (`AGENTS.md`, Spec-Driven Workflow).

**Tests**: Included for User Story 2. The spec requires carry-over and fingerprint tests (FR-018, FR-019), and the
plan's Verification table names a test for each requirement. The workspace first compiles on the runner without the
carry-over (T022 to T027); then each new test is written and seen to fail for the expected reason before its fix. User Story 1 changes no code path, so its checks are commands, not new tests.

> **Revised 2026-12-26**: the carry-over of `refinery`-made databases described here was removed on the maintainer's
> order, because no kafkade app has real-world data. Such a file is now refused unchanged; see
> [the plan's revision](plan.md#2026-12-26-the-carry-over-removed).

**Organization**: Two user stories, each its own pull request. User Story 1 merges first; User Story 2 starts only when
kafkade-core v0.1.0 exists.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies on incomplete tasks)
- **[Story]**: Which user story this task belongs to (US1, US2)
- Paths are relative to the repository root; `../kafkade-core/` is the kafkade-core checkout next to it

## Path Conventions

Rust crates in `crates/<crate>/src/` with unit tests in the same file (`#[cfg(test)] mod tests`) and integration tests
in `crates/<crate>/tests/`; the app in `toku-apple/`. Commands are in [quickstart.md](quickstart.md). Field constraints
are cited as `data-model.md` *Entity.field* and not restated.

## Phase 1: Setup (Shared Infrastructure)

**Purpose**: a baseline, so later failures can be told apart from ones that existed before.

- [X] T001 Record the baseline in the plan's Verification notes: `cargo deny --manifest-path crates/toku-ffi/Cargo.toml --locked check advisories` passes, and `cargo test -p toku-db -p toku-meta` passes, on an unchanged checkout (verified: advisories ok; 312 passed, 0 failed)

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: none. The two stories share no code: User Story 1 touches licence files, documents, `deny.toml` and one
fixture; User Story 2's prerequisites are outside this repository and are listed at the start of its phase.

---

## Phase 3: User Story 1 - toku is under the common licence (Priority: P1) 🎯 MVP

**Goal**: every package and current document says AGPL-3.0-only with the names policy, material from elsewhere keeps
its terms, and the gating Security audit checks licences on what the app ships.

**Independent Test**: quickstart [User Story 1](quickstart.md#user-story-1-the-licence-its-own-pull-request), steps 1
to 5.

### Implementation for User Story 1

- [X] T002 [P] [US1] Replace `LICENSE` with the AGPL-3.0 text, byte for byte the same as `../kafkade-core/LICENSE` (FR-001) (verified: `cmp LICENSE ../kafkade-core/LICENSE` identical)
- [X] T003 [P] [US1] Create `TRADEMARKS.md` adapted from `../kafkade-core/TRADEMARKS.md`: covers **toku**, its mark, wordmark, lockups and app icon (see `brand/brand-guidelines.md`) and the bundle identifier `com.kafkade.toku` (`toku-apple/project.yml:50`), links kafkade-core's policy for the other kafkade names, and keeps the same "You may", "If you distribute a changed version" and "Please ask first" rules ([research R13](research.md#r13-other-licence-statements-found-in-review), FR-002) (verified: review against kafkade-core's TRADEMARKS.md and fond's names-policy contract)
- [X] T004 [P] [US1] In `Cargo.toml`, set `[workspace.package] license = "AGPL-3.0-only"`; leave every crate's `license.workspace = true` as is (FR-001) (verified: `Cargo.toml:37`)
- [X] T005 [US1] In `deny.toml`, add a `[licenses]` section per `data-model.md` *Licence allow-list.[licenses] allow* and *Licence allow-list.[licenses] exceptions* ([research R1, R2](research.md#r2-the-licence-checks-configuration)), with `confidence-threshold = 0.8`, and rewrite the header comment's "Only advisories are checked" line to say advisories and licences are checked, naming the exception's reason (spec D1). Keep `[graph]` and `[advisories]` unchanged (FR-004) (verified: cargo-deny 0.22.2 and 0.19.9 `advisories ok, licenses ok`)
- [X] T006 [US1] In `.github/workflows/validate.yml`, change the Security audit step to `cargo deny --manifest-path crates/toku-ffi/Cargo.toml --locked check advisories licenses` and update the job's comment; keep the job's name and `needs` (spec D2, FR-005). Depends on T005 (verified: `actionlint` clean; job name and `needs` unchanged)
- [X] T007 [US1] Prove the check bites: run the T006 command (expect pass), remove the `sqlcipher-src` exception, run again (expect a failure naming `sqlcipher-src`, `blessing`, `WTFPL`), restore it (FR-005, SC-002). Depends on T005 (verified: cargo-deny 0.22.2 without the exception: `licenses FAILED`, rejected `sqlcipher-src` `blessing`/`WTFPL`; restored: `licenses ok`)
- [X] T008 [P] [US1] In `README.md`, change "Open source. MIT licensed. Contributions welcome." to say AGPL-3.0-only, that outside code isn't accepted yet (linking kafkade-core's [licensing decision](https://github.com/kafkade/kafkade-core/blob/main/docs/licensing.md#what-it-costs)), and rewrite `## License` like kafkade-core's README (licence file, one sentence on the AGPL, `TRADEMARKS.md`). In `## Acknowledgments`, add that recorded Open Library responses in the tests are Open Library's catalogue data and that the bundled brand fonts are under the SIL Open Font License 1.1 (FR-003, FR-006, FR-007) (verified: README `Open source` line, `## License`, `## Acknowledgments`)
- [X] T009 [P] [US1] In `CONTRIBUTING.md`, rewrite `## License` to say the project is AGPL-3.0-only, that outside code isn't accepted until there is a rule for it (link as in T008), and that the names are covered by `TRADEMARKS.md`; adjust the opening so it doesn't invite code contributions (FR-006, FR-007) (verified: opening, importer line and `## License` in CONTRIBUTING.md)
- [X] T010 [P] [US1] In `AGENTS.md`, change the Conventions line `**License**: MIT — all contributions must be compatible` to AGPL-3.0-only with the names policy, linking `TRADEMARKS.md` and kafkade-core's licensing decision (FR-006) (verified: AGENTS.md Conventions License line)
- [X] T011 [P] [US1] Replace the remaining MIT statements: `PRODUCT.md` (Capabilities and Constraints), `brand/brand-guidelines.md` (`## Licensing`: the code is AGPL-3.0-only and the names and marks are covered by `TRADEMARKS.md`; keep the OFL font line), and the relay image label in `crates/toku-sync/Dockerfile:67` (`org.opencontainers.image.licenses="AGPL-3.0-only"`). Leave `.specify/presets/kafkade/preset.yml` (agentkit's own licence) ([research R13](research.md#r13-other-licence-statements-found-in-review), FR-006) (verified: PRODUCT.md, brand guidelines `## Licensing`, `crates/toku-sync/Dockerfile:67`)
- [X] T012 [P] [US1] In `ROADMAP.md`, mark decision row 16 and decision-table row 9 as replaced by AGPL-3.0-only following kafkade-core's licensing decision of 2026-12-25 (link it), add a dated note at the top of §11.1 saying the same while leaving the old table as history, and change the tree comment `LICENSE # MIT` to `AGPL-3.0-only` (FR-006, FR-009) (verified: rows 16 and 9 marked replaced, §11.1 note, tree comment)
- [X] T013 [P] [US1] Remove the `bio` field from `crates/toku-meta/tests/fixtures/author_OL79034A.json` (plan P2), and add `crates/toku-meta/tests/fixtures/README.md` saying the files are responses recorded from the Open Library API, trimmed, and are Open Library's catalogue data ([research R3](research.md#r3-material-from-elsewhere)); `cargo test -p toku-meta` passes (FR-003) (verified: `bio` removed with the file's own JSON layout; `cargo test -p toku-meta` 38 passed, 0 failed)
- [X] T014 [US1] In `CHANGELOG.md`, add under `## [Unreleased]` a `### Changed` entry: toku is licensed AGPL-3.0-only, with the names policy in `TRADEMARKS.md`, following kafkade-core's licensing decision; versions released before, including the crates on crates.io, stay available under MIT. Date it with the day the licence pull request merges (the maintainer fills it in when merging), not an earlier day. Don't touch released sections (FR-008, FR-009) (verified: `### Changed` entry under Unreleased dated 2026-12-26, with a comment for the maintainer to change it if the merge is later)
- [X] T015 [US1] Run quickstart User Story 1 steps 1 to 5 and `git diff --stat -- docs/adr docs/validations` (expect empty); record each command and result in the plan's Verification rows FR-001 to FR-009, SC-001 and SC-002 (verified: see the plan's Verification rows FR-001 to FR-009, SC-001, SC-002)
- [X] T016 [US1] **Maintainer**: review, commit and open the licence pull request; merge it once its `Validate` gate passes, before any User Story 2 change merges (kafkade-core FR-022) (verified: merged as #350 (8d67427); its Security audit with the licence check passed, run 52017064680)

**Checkpoint**: toku is AGPL-3.0-only. Nothing about migrations has changed.

---

## Phase 4: User Story 2 - toku migrates with the shared runner (Priority: P1)

**Goal**: both migration sets run on kafkade-core's runner, `refinery` is gone, test libraries carry over once, and
the SQLCipher advisory is fixed.

**Independent Test**: quickstart [User Story 2](quickstart.md#user-story-2-the-runner-after-kafkade-core-v010-and-after-user-story-1-merges),
steps 1 to 7.

### Prerequisites for User Story 2

- [X] T017 [US2] **Maintainer**, in kafkade-core: the runner contract (`../kafkade-core/specs/003-store-migration-runner/contracts/runner.md`) says `adopt` works inside a transaction the caller already holds (plan P1), and kafkade-core's tests cover it, before v0.1.0 is built. (On 2026-12-26 kafkade-core's uncommitted `crates/kafkade-store/src/runner.rs` already does this with a savepoint; the contract text and a test still need to say so.) (verified: at kafkade-core `v0.1.0`, `contracts/runner.md` says `adopt` works inside the caller's transaction; test `adopt_joins_the_apps_transaction` in `crates/kafkade-store/tests/runner.rs`)
- [X] T018 [US2] Confirm the gate: tag `v0.1.0` exists on kafkade-core, its own tests pass at that tag (including `migrate_to_stops_at_the_step` in `crates/kafkade-store/tests/runner.rs`), T016's pull request has merged, and v0.1.0's public `kafkade_store` API matches the names this plan uses (`Migration`, `MigrationSet::{new, progress, migrate, migrate_to, adopt, fingerprints}`, `Progress`, `StoreError`), including `adopt` inside a caller's transaction. If a name or behaviour differs, stop and propose a plan revision (verified: tag `v0.1.0` = `0ae8518`; its API exports `Migration`, `MigrationSet::{new, check, progress, migrate, migrate_to, adopt, fingerprints}`, `Progress`, `StoreError`; `adopt` joins a caller's transaction (`adopt_joins_the_apps_transaction`); `apply_up_to` commits each step at the tag; toku's SQL uses no forbidden statement or `PRAGMA`)

### Dependencies for User Story 2

- [X] T019 [US2] Before removing `refinery`, generate real legacy fixtures with the current build: an ignored unit test `make_refinery_fixtures` in the tests module of `crates/toku-db/src/database.rs` (calling `migration_runner()`) and one in `crates/toku-sync/src/db.rs` (calling `migrations::runner()`), each run once with `cargo test -p <crate> -- --ignored make_refinery_fixtures`, that runs today's `refinery` runner to step 10 and to step 27 for the library, and to step 10 for the relay, inserts a few made-up rows, `VACUUM`s, and writes `crates/toku-db/tests/fixtures/refinery-v10.db`, `refinery-v27.db` and `crates/toku-sync/tests/fixtures/refinery-v10.db`, with a `README.md` beside each saying which build and command made them. Add `.gitignore` exceptions after its `*.db` line (`!crates/toku-db/tests/fixtures/*.db`, `!crates/toku-sync/tests/fixtures/*.db`) so the fixtures can be committed, and confirm with `git check-ignore` that they no longer match. The generators are deleted in T020, so nothing keeps depending on `refinery` ([contract](contracts/library-inspection.md)) (verified: `refinery-v10.db`, `refinery-v27.db`, relay `refinery-v10.db` made from `8d67427`; headers 0/0, rollback journal, history 1..k with file names; `git status -uall` lists them after the `.gitignore` exceptions)
- [X] T020 [US2] Delete both `make_refinery_fixtures` generators from T019. In `Cargo.toml` `[workspace.dependencies]`, add `kafkade-store = { git = "https://github.com/kafkade/kafkade-core", tag = "v0.1.0", version = "0.1.0" }` and set `rusqlite` to `0.44` (same features); in `crates/toku-db/Cargo.toml` and `crates/toku-sync/Cargo.toml`, remove `refinery` and add `kafkade-store.workspace = true`, keeping `toku-db`'s `sqlcipher` and `sqlcipher-vendored-openssl` features; refresh `Cargo.lock` with `cargo update -p rusqlite -p kafkade-store` (FR-010, FR-011). The build fails until the baseline (T022 to T026) (verified: generators removed; `cargo update -p rusqlite` → rusqlite 0.44.0, libsqlite3-sys 0.41.0, sqlcipher-src 421.0.0 for the app (422.0.0 only via the wasm32 `sqlite-wasm-rs`), kafkade-store `v0.1.0#0ae85185`, refinery removed)
- [X] T021 [US2] In `deny.toml`, add `[sources]` per `data-model.md` *Licence allow-list.[sources]* (including `required-git-spec = "tag"`), remove the RUSTSEC-2026-0502 entry and its comment from `[advisories] ignore` (per *Licence allow-list.[advisories] ignore*), and update the header comment; in `.cargo/audit.toml`, remove `RUSTSEC-2026-0502` and its paragraph; in `.github/workflows/validate.yml`, make the Security audit run `check advisories licenses sources` (FR-010, FR-012). Depends on T020 (verified: cargo-deny 0.22.2 `check advisories licenses sources` → all ok with no RUSTSEC-2026-0502 ignore; actionlint clean)

### Baseline on the runner (compiles; no carry-over yet)

These tasks replace `refinery` everywhere it is used, so the workspace builds again after T020. Legacy files are still
refused at this point, which is what makes the tests below fail for the right reason.

- [X] T022 [US2] In `crates/toku-db/src/database.rs`, replace `embed_migrations!` and `migration_runner()` with `pub static LIBRARY_MIGRATIONS: MigrationSet` named `toku-library`, listing all 27 files in step order with `include_str!`, per `data-model.md` *Migration sets.Set name* and *Migration sets.Steps* (kafkade-core plan P2: an explicit list). Add one private `migrate(conn)` used by `open`, `open_existing`, `open_in_memory` and `open_encrypted`, in the order `data-model.md` *A library's state on open* gives: key (encrypted only), foreign keys on, `progress` (return its refusal), `LIBRARY_MIGRATIONS.migrate`, and only after it succeeds, `journal_mode=WAL`, so no refusal, whether from `progress` or from `migrate`, follows a write. Leave a clearly marked place for the carry-over (T032). Export `LIBRARY_MIGRATIONS` from `crates/toku-db/src/lib.rs` (FR-013). Depends on T020, T017 (verified: `cargo build --workspace`)
- [X] T023 [US2] In `crates/toku-db/src/error.rs`, make `DbError::Migration` wrap `kafkade_store::StoreError` with the same `migration error: …` message, and add a carry-over refusal that names the set and step found, per `data-model.md` *Errors* (FR-016). Depends on T020 (verified: `cargo build --workspace`; the carry-over refusal is a separate `DbError::LegacyHistory`, added with T032, since `DbError::Migration` wraps the runner's `StoreError`)
- [X] T024 [US2] In `crates/toku-db/src/library_check.rs`, make `current_schema_version()` return the set's last step and `inspect_connection` read `LIBRARY_MIGRATIONS.progress(conn)` for marked files; the `refinery` fallback comes in T034. Keep `LibraryInspection` and the FFI JSON unchanged. Depends on T022 (verified: `cargo build --workspace`)
- [X] T025 [US2] Move every older-step test to `LIBRARY_MIGRATIONS.migrate_to`: `crates/toku-db/tests/migration_v26.rs` (25; drop its own `embed_migrations!`), `crates/toku-db/src/reading.rs` (20), `crates/toku-db/src/library_query.rs` (4) and `crates/toku-db/src/library_check.rs` (`MIN_MOVABLE_SCHEMA_VERSION`); each test's assertions stay as they are (FR-017). Depends on T022 (verified: the four tests pass on `migrate_to`)
- [X] T026 [US2] In `crates/toku-sync/src/db.rs`, define `pub static SYNC_SERVER_MIGRATIONS: MigrationSet` named `toku-sync-server` with the 10 files, per `data-model.md` *Migration sets.Set name* and *Migration sets.Steps*; in `SyncDatabase::open`, set `foreign_keys` and `busy_timeout` first (connection settings), then `progress`, `migrate`, and `journal_mode=WAL` only after it succeeds, as T022 does, mapping failures to `SyncError::Migration(String)` per `data-model.md` *Errors*; export it from `crates/toku-sync/src/lib.rs` (FR-013). Depends on T020, T017 (verified: `cargo build --workspace`)
- [X] T027 [US2] Baseline check: `cargo build --workspace`, `cargo test -p toku-db -p toku-sync -p toku-ffi -p toku-export` pass, and `grep -rn refinery crates --include=*.rs --include=Cargo.toml` finds nothing. Depends on T022 to T026 (verified: `cargo test -p toku-db -p toku-sync -p toku-ffi -p toku-export` → 471 passed, 0 failed; `refinery` appears only in two doc comments describing the step numbering)

### Tests for User Story 2 (write first, see them fail against the baseline)

- [X] T028 [P] [US2] Create `crates/toku-db/tests/migration_runner.rs`. Legacy files come from T019's real fixtures (copied to a temp dir) for the valid cases, and from a helper for malformed ones: it runs the SQL files directly and writes `refinery_schema_history` as refinery 0.10 did (`version INT4 PRIMARY KEY, name VARCHAR(255), applied_on VARCHAR(255), checksum VARCHAR(255)`, one row per applied step with its file's name). Tests, one per row of `data-model.md` *A library's state on open*: (a) a fingerprint test comparing a committed list against `toku_db::LIBRARY_MIGRATIONS.fingerprints()`, one entry per step per `data-model.md` *Fingerprint list.step* and *Fingerprint list.fingerprint*, values left empty for now; (b) carry-over of `refinery-v27.db` and `refinery-v10.db`: rows kept, marked, history gone, a second open changes nothing; (c) refusals, each meeting `data-model.md`'s "What unchanged means" (rollback-journal files: bytes identical, no `-wal` or `-shm`): a history past 27, an empty history, a gapped history, the relay's legacy file at step 10 and a helper-made relay file at step 1 (which shares the step name `initial_schema` but lacks `books`), a marked sync-server file, and an unmarked file with tables and no history; (d) an empty `refinery_schema_history` on an already-marked library is ignored; (e) with `--features sqlcipher-vendored-openssl` (`#[cfg(feature = "sqlcipher")]`), a legacy file created with a key and opened with `Database::open_encrypted` is carried over, and opening it without the key is refused without changes; (f) a refusal's message names the set and step and contains none of the inserted row values (FR-014, FR-016, FR-018) Expected to fail at this point: carry-over cases, and (a) until T036 (verified: on the baseline, `released_steps_keep_their_fingerprints`, `a_library_made_by_refinery_is_carried_over_once`, `a_history_past_the_last_step_is_refused_unchanged` (message) and the encrypted carry-over failed; the refusal tests already passed)
- [X] T029 [P] [US2] Create `crates/toku-sync/tests/migrations.rs` with the same fingerprint, carry-over (from `crates/toku-sync/tests/fixtures/refinery-v10.db`) and refusal tests for `toku_sync::SYNC_SERVER_MIGRATIONS` (10 steps), including legacy library files at step 10 and at step 1 (which lacks `libraries` and `ops`) opened as a relay database being refused unchanged, per `data-model.md` *Fingerprint list.step*, *Fingerprint list.fingerprint* and *A library's state on open* (FR-014, FR-018, FR-019). Expected to fail at this point: carry-over cases, and the fingerprint test until T036 fills its list (verified: on the baseline, fingerprints, carry-over and the past-10 message failed; refusals passed)
- [X] T030 [P] [US2] Add library-check tests for each column of `data-model.md` *The library check's reading* (*LibraryInspection.is_toku_library*, *LibraryInspection.schema_version*, *LibraryInspection.current_schema_version*): in the tests module of `crates/toku-db/src/library_check.rs`, a carried-over library at k, a legacy library not yet carried over at k (built as in T028), a library marked past 27, a marked sync-server file, legacy relay files at step 10 and at step 1 (each asserting both `is_toku_library: false` and `schema_version: null`), and an unmarked file with tables, each checking the file's bytes don't change; and in the tests module of `crates/toku-ffi/src/lib.rs`, `toku_inspect_library` on a temp copy of T019's `crates/toku-db/tests/fixtures/refinery-v10.db` returns `is_toku_library: true` and `schema_version: 10`, because the app's `LegacyLibraryMigrationTests` build their fixture through the FFI ([contract](contracts/library-inspection.md), FR-015). Expected to fail at this point: the legacy rows (verified: on the baseline, only `a_library_made_by_refinery_reads_its_history_until_carried_over` and `inspect_reads_a_library_made_by_refinery` failed)
- [X] T031 [P] [US2] In the tests module of `crates/toku-db/src/crypt_migrate.rs` (`#[cfg(feature = "sqlcipher")]`), add round-trip tests: a marked plaintext library encrypted with `encrypt_to` and a marked encrypted library decrypted with `decrypt_to` keep `user_version` and `application_id`, and reopen through `Database::open_encrypted` / `Database::open` with their rows; and, in both directions for an unmarked legacy library (T019's `refinery-v10.db`), two separate tests: the copy keeps the history table and zero header fields (preservation), and the copy is carried over on its next open (reopening) ([research R10](research.md#r10-encrypting-and-decrypting-a-library-found-in-review)). Expected to fail at this point: the marked round trips (until T035) and the legacy reopening tests (until T032); the legacy preservation tests already pass (verified: with `sqlcipher-vendored-openssl`, `a_marked_library_keeps_its_marks_both_ways` and `a_legacy_library_opens_after_encrypting_and_decrypting` failed; `a_legacy_library_keeps_its_history_both_ways` passed)

### Implementation for User Story 2

- [X] T032 [US2] In `crates/toku-db/src/database.rs`, add the carry-over between `progress` and `migrate` in `migrate(conn)`, per `data-model.md` *A library's state on open*: `BEGIN IMMEDIATE` with a guard that runs `ROLLBACK` on any early return; read the state again (already marked → `COMMIT` and continue); check it is a legacy history for this set and in range, using a `pub(crate)` function `legacy_history(conn, set)` in a new `crates/toku-db/src/legacy.rs` that returns the history's step k and whether it is in range or ahead, per `data-model.md` *A library's state on open* (T034 reuses it); `adopt(k)`; `DROP TABLE refinery_schema_history`; `COMMIT`. A history that is ahead, or not this set's, is refused with the error T023 adds. Mark it `// Temporary (kafkade-core D3): remove once no library from before the runner can exist.` In the file's tests module, add two unit tests of the carry-over function itself: (1) the recheck, deterministically: connection B reads progress (unmarked), connection A then carries the same file over, then B runs the carry-over and succeeds because the state under its lock is already marked; (2) rollback: a `#[cfg(test)]` fault point fails after `adopt` and the successful `DROP TABLE`, before `COMMIT`; after reopening, both header fields are 0 and `refinery_schema_history` is back with all its original rows (FR-014). Depends on T027 (verified: `legacy.rs` `legacy_history`; carry-over in `database.rs` with unit tests `a_carry_over_that_loses_the_race_succeeds` and `a_failed_carry_over_leaves_the_library_as_it_was`; refusals are `DbError::LegacyHistory`, see data-model Errors)
- [X] T033 [US2] In `crates/toku-sync/src/db.rs`, add the same temporary carry-over to `SyncDatabase::open` for `toku-sync-server`, with the same two unit tests (FR-014). Depends on T027 (verified: `cargo test -p toku-sync --test migrations` carry-over and refusals pass; the relay's copy of the predicate lives in `db.rs`'s `legacy` module)
- [X] T034 [US2] In `crates/toku-db/src/library_check.rs`, add the `refinery` fallback: inside one read transaction, read `progress` and, only for "unmarked, not empty", the history through T032's `legacy_history`, mapping every state per `data-model.md` *The library check's reading* ([contract](contracts/library-inspection.md), FR-015). Depends on T032 (verified: `read_step` in one read snapshot; library-check and FFI tests pass)
- [X] T035 [US2] In `crates/toku-db/src/crypt_migrate.rs`, after `sqlcipher_export('toku_target')` and before `DETACH`, copy the source's `user_version` and `application_id` to `toku_target` per `data-model.md` *Encrypting and decrypting a copy*; in `crates/toku-cli/src/main.rs` (encrypt near line 1432, decrypt near line 1530), before swapping files, compare the source's and the copy's header fields and legacy history step as `data-model.md` *Encrypting and decrypting a copy* says (not the runner's `progress`, which refuses unmarked legacy files) ([research R10](research.md#r10-encrypting-and-decrypting-a-library-found-in-review)). Depends on T027 (verified: `migration_marks` + `copy_header`; CLI `verify_migration_marks`; crypt_migrate round trips pass with `sqlcipher-vendored-openssl`; `cargo clippy -p toku-cli --features sqlcipher` clean)
- [X] T036 [US2] Fill the committed fingerprint lists in `crates/toku-db/tests/migration_runner.rs` and `crates/toku-sync/tests/migrations.rs` from `fingerprints()` on the unchanged SQL files (they are the released steps), then check FR-019: add one space to each set's `V1__initial_schema.sql`, see the test fail naming step 1, undo the edit, and confirm `git diff --stat -- crates/toku-db/migrations crates/toku-sync/migrations` is empty (FR-013, FR-019). Depends on T028, T029 (verified: both lists filled; a one-space edit to each V1 fails with "released step 1 changed"; edits undone, `git diff -- …/migrations` empty)
- [X] T037 [US2] Run `cargo test -p toku-db`, `cargo test -p toku-db --features sqlcipher-vendored-openssl`, `cargo test -p toku-ffi`, `cargo test -p toku-export` and `cargo test -p toku-sync`; T028 to T031 now pass along with every existing test, including the backup tests that read earlier formats. Fix code, not tests, unless a test assumed `refinery` itself (FR-014 to FR-018, FR-021) (verified: toku-db 288, toku-db+SQLCipher 298, toku-ffi 78, toku-export 27, toku-sync 98 passed; 0 failed. After the review fixes: active packages 759, toku-db+SQLCipher 299, toku-sync 98, 0 failed)

### Documentation for User Story 2

- [X] T038 [P] [US2] Update current descriptions of `refinery` (FR-020): in `AGENTS.md`, the `toku-db/` architecture line, the Conventions rule "**Database migrations**: Use `refinery` …" (now: kafkade-core's migration runner, `kafkade-store`, with an explicit list of steps that never change once released and a fingerprint test), and the persisted-formats paragraph ("refinery migrations in …"); in `ROADMAP.md`, the current mentions (Phase 0 bullet, Migration strategy, the §11 tech table row); in `docs/validations/apple-xcframework-sqlcipher.md`, a dated update under "Dependency note" saying #291 is fixed by rusqlite 0.44 and `sqlcipher-src` 421. Leave ADRs as history (verified: AGENTS.md lines for `toku-db/`, Database migrations and persisted formats; ROADMAP four mentions; validation note update; ADRs unchanged)
- [X] T039 [P] [US2] In `CHANGELOG.md` under `## [Unreleased]`, add: `### Changed` toku migrates its library with kafkade-core's runner, and libraries from earlier builds are carried over the first time they open; once opened by this build, a library can't be opened by an earlier build, while backups still restore in both directions ([research R11](research.md#r11-backups-and-older-builds-found-in-review)); `### Security` the SQLCipher build moves to SQLCipher 4.21.0 (SQLite 3.54.1), fixing RUSTSEC-2026-0502 (#291) (verified: `### Changed` runner entry and `### Security` SQLCipher entry; the older #291 sentence now points to the fix; markdownlint 0 issues)

### Checks for User Story 2

- [X] T040 [US2] Run quickstart User Story 2 steps 1, 2 (the `cargo deny` part), 4 and 5, plus the active packages' `cargo fmt --all --check`, `cargo clippy … --all-targets -- -D warnings` and `cargo test` as `.github/workflows/validate.yml` runs them, `cargo build -p toku-cli`, and `cargo build -p toku-cli --features sqlcipher` (the encrypt and decrypt code T035 changes); record results in the plan's Verification rows FR-010 to FR-020, SC-003 and SC-004 (verified: see the plan's Verification rows FR-010 to FR-020, SC-003, SC-004)
- [X] T041 [US2] Run quickstart User Story 2 step 6: `toku-apple/build-xcframework.sh`, `swift test` in `toku-apple/TokuKit`, and `LegacyLibraryMigrationTests` on macOS (check `ps` for other projects' `xcodebuild` runs first); record the results (verified: `build-xcframework.sh` done; TokuKit `swift test` 101 tests, 0 failures; `LegacyLibraryMigrationTests` on macOS 28 tests, 0 failures, `** TEST SUCCEEDED **`; rerun after the review fixes with the same results)
- [X] T042 [US2] **Maintainer**: review, commit and open the runner pull request; merge once its `Validate` gate (including the Apple jobs) and the separate, non-gating *SQLCipher feature (toku-db)* job both pass, and record both results in the plan's FR-021 row (FR-021); after merging, close #291, run `audit.yml` by hand, and record that it reports no RUSTSEC-2026-0502 in the SC-005 row (verified: #351 merged as `151b664` with `Validate` and the SQLCipher job passing (run 52028889350); #291 closed; whole-lockfile `cargo audit` on merged `main` exits 0 without RUSTSEC-2026-0502, run locally since `audit.yml` hasn't run since the merge)

**Checkpoint**: toku is on the runner. `refinery` is gone, and #291 is closed.

---

## Phase 5: Verification and documentation

**Purpose**: evidence and the cross-repository follow-up.

- [X] TV01 Fill the plan's Verification table with each command, result and evidence; mark anything not yet possible as `Blocked: reason` (verified: every row filled; FR-021, SC-005 and SC-006 marked Blocked until the pull request and merge)
- [X] TV02 Confirm the changelog's `Unreleased` entries from T014 and T039 and the docs from T008 to T012 and T038 match what shipped (verified: changelog Changed/Security entries and AGENTS.md, ROADMAP.md, validation note match the code)
- [X] TV03 Tell the maintainer which of kafkade-core's T023 to T034 this work satisfies, and that kafkade-core's version check should now read toku on `v0.1.0` (SC-006); tick nothing in kafkade-core without its own evidence (verified: reported to the maintainer in the completion summary)
- [X] TV04 If the maintainer authorizes it (plan P4), draft the issue for legal and third-party notices in the app, as [research R12](research.md#r12-legal-notices-inside-the-app-found-by-comparing-with-fond) describes, modelled on kafkade/fond#270, for the maintainer to open (done: opened as #352 at the maintainer's request)

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**: none.
- **Foundational (Phase 2)**: empty.
- **User Story 1 (Phase 3)**: after T001.
- **User Story 2 (Phase 4)**: after T016 has merged, T017 is done in kafkade-core, and v0.1.0 exists (T018).
- **Verification (Phase 5)**: TV01 and TV02 after each story; TV03 after T042; TV04 whenever the maintainer asks.

### User Story Dependencies

- **User Story 1**: independent; merges first (kafkade-core FR-022).
- **User Story 2**: depends on User Story 1 having merged, and on kafkade-core (T017, v0.1.0). It shares no files'
  content with User Story 1 except `deny.toml`, `validate.yml`, `AGENTS.md`, `ROADMAP.md` and `CHANGELOG.md`, which it
  edits on top of the merged licence change.

### Within User Story 2

- T019 before T020 (it needs `refinery`); T028 to T031 use its fixtures.
- T020 → T021; T020 → baseline T022 to T026 (T022 and T026 also need T017) → T027.
- T027 → tests T028 to T031, which fail for the expected reasons → T032, T033, T035 (T034 after T032) → T036 → T037.
- T038 and T039 any time after T018; T040 and T041 after T037; T042 last.

### Parallel Opportunities

- User Story 1: T002, T003, T004, T008 to T013 touch different files and can run together; T005 → T006 → T007 run in
  order; T014 after the others; T015 last.
- User Story 2: T022 to T025 in `toku-db` alongside T026 in `toku-sync`; T028 to T031 together; T032, T033 and T035 touch different files and can run together, and T034 follows T032; T038 and T039 together.

---

## Parallel Example: User Story 1

```text
Task: "T002 Replace LICENSE with ../kafkade-core/LICENSE"
Task: "T003 Create TRADEMARKS.md"
Task: "T004 license in Cargo.toml"
Task: "T008 README.md"  Task: "T009 CONTRIBUTING.md"  Task: "T010 AGENTS.md"
Task: "T011 PRODUCT.md and brand guidelines"  Task: "T012 ROADMAP.md"  Task: "T013 fixture bio"
```

## Parallel Example: User Story 2

```text
Task: "T022 to T025 baseline in crates/toku-db"   alongside   Task: "T026 baseline in crates/toku-sync"
# after T027
Task: "T028 crates/toku-db/tests/migration_runner.rs"
Task: "T029 crates/toku-sync/tests/migrations.rs"
Task: "T030 library_check.rs and toku-ffi tests"
Task: "T031 crypt_migrate.rs tests"
# then
Task: "T032 database.rs and legacy.rs"  Task: "T033 toku-sync db.rs"  Task: "T035 crypt_migrate.rs and toku-cli"
# then
Task: "T034 library_check.rs"
```

---

## Implementation Strategy

### MVP First (User Story 1 Only)

1. T001 baseline.
2. Phase 3: User Story 1.
3. **Stop and validate** with quickstart User Story 1, then the maintainer opens and merges the licence pull request.

### Incremental Delivery

1. Licence pull request (User Story 1) → merged.
2. kafkade-core: T017, then v0.1.0.
3. Runner pull request (User Story 2) → merged; #291 closed.
4. Phase 5.

---

## Notes

- [P] tasks = different files, no dependencies on incomplete tasks.
- toku is paused on everything else; don't widen either pull request.
- Agents never commit, push, tag or open pull requests; tasks marked **Maintainer** are the maintainer's.

## Completion rules

- Tick a task only after its check passes, and note the evidence on the task line, for example
  `- [x] T031 … (verified: cargo test -p toku-db passed)`.
- If the implementation contradicts the plan, stop and propose a revision for the plan's "Revisions" section instead
  of changing the design silently.
- Follow the repository's Git policy; don't commit unless `AGENTS.md` allows it.
