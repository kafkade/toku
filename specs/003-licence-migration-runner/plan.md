# Implementation Plan: The common licence, then kafkade-core's migration runner

**Branch**: `003-licence-migration-runner` (a name only; the maintainer creates branches) | **Date**: 2026-12-26 |
**Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/003-licence-migration-runner/spec.md`

**Status**: Implemented (licence: #350; runner: #351).

## Summary

Two pull requests, in order.

1. **Licence** (User Story 1, now): replace MIT with AGPL-3.0-only in `LICENSE` and the workspace `license`, add
   `TRADEMARKS.md` adapted from kafkade-core's, update every current licence statement, and remove the one piece of
   third-party prose found in a test fixture. Add a licence section to `deny.toml` (with an exception for
   `sqlcipher-src`, D1) and add `licenses` to the gating Security audit's cargo-deny command (D2).
2. **Runner** (User Story 2, after kafkade-core v0.1.0 exists and the licence pull request has merged): install
   `kafkade-store` from the tag, move `rusqlite` to 0.44, remove `refinery`, list both sets explicitly, carry over
   `refinery`-made databases once, read the runner's progress in the library check, move older-step tests to
   `migrate_to`, add fingerprint and carry-over tests, and drop the RUSTSEC-2026-0502 ignore (#291).

The runner's design is kafkade-core's
([plan](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/plan.md),
[contract](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/contracts/runner.md)).
One gap found while planning needs kafkade-core's attention first: carrying over in one transaction needs `adopt` to
work inside a transaction toku already holds (P1, [research R6](research.md#r6-carrying-over-and-the-runners-adopt)).

## Technical Context

**Language/Version**: Rust, edition 2024, `rust-version` 1.92 (kafkade-store needs 1.91, rusqlite 0.44 needs 1.89).

**Primary Dependencies**: Story 1 adds none. Story 2 adds `kafkade-store` (git, tag `v0.1.0`), moves `rusqlite` 0.41 to
0.44 (`libsqlite3-sys` 0.41, `sqlcipher-src` 421.0.0), and removes `refinery` 0.10.

**Storage**: SQLite library (`toku.db`, plaintext or SQLCipher) and the dormant relay's SQLite database. Tables don't
change; progress moves from `refinery_schema_history` to the file header.

**Testing**: `cargo test` for the active packages, `cargo test -p toku-db --features sqlcipher-vendored-openssl`,
`cargo test -p toku-sync` locally, `cargo deny`, TokuKit `swift test`, and the app's `LegacyLibraryMigrationTests`.

**Target Platform**: the shipped graph is `toku-ffi` for iOS, the iOS simulator and macOS (arm64). The relay and CLI
build on Linux in the non-gating job.

**Project Type**: Cargo workspace plus a SwiftUI app over a C FFI.

**Performance Goals**: none new. Opening a current library reads two header fields instead of one table; a carry-over
happens once per library.

**Constraints**: toku is paused except for this and security fixes. No table, migration file, backup format, sync
protocol or FFI change. CI job names stay (branch protection in `kafkade/github-infra`). No dependency may arrive from
GitHub except kafkade-core.

**Scale/Scope**: 27 + 10 migration steps; about 15 files in each pull request (listed below).

No item needs clarification. The details are in [research.md](research.md).

## Constitution Check

Checked against `AGENTS.md`, which the constitution points to.

| Rule | How this plan meets it | Result |
| --- | --- | --- |
| Local-first | No runtime network use. The git dependency is fetched at build time only | Pass |
| No social features | Not touched | Pass |
| User data ownership | Formats, export and backup unchanged. Carrying over never deletes or resets a library; refusals change nothing | Pass |
| Import as a superpower | Importers unchanged; their tests run on the new runner | Pass |
| iPhone + Mac first; Rust core | Rust only. No Swift change; the FFI JSON keeps its shape ([contract](contracts/library-inspection.md)) | Pass |
| Data boundary rule | Unchanged: no data leaves the device; encryption at rest as before | Pass |
| Error handling | `thiserror` in `toku-db` and `toku-sync`; no `unwrap()` in the carry-over path | Pass |
| Database migrations | "Use refinery" becomes "use kafkade-core's runner" (FR-020). Steps stay idempotent and each runs once | Pass |
| Spec-driven workflow | Required: persisted data and migrations change. This spec, then plan, tasks and implementation, each approved | Pass |
| Git policy | Agents leave changes uncommitted; the maintainer commits and opens both pull requests | Pass |
| CI / infrastructure | Only the Security audit's command changes; no job is added, renamed or removed, so `Validate` and `kafkade/github-infra` stay as they are | Pass |
| Specs are not releases | `Unreleased` changelog entries only; no version bump | Pass |

Re-checked after the design below: still passes.

## Project Structure

### Documentation (this feature)

```text
specs/003-licence-migration-runner/
├── spec.md
├── plan.md                         # this file
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   └── library-inspection.md       # the FFI library check keeps its shape and meaning
├── checklists/requirements.md
└── tasks.md                        # made by /speckit-tasks after approval
```

### Source code: User Story 1 (licence pull request)

```text
LICENSE                                         # AGPL-3.0 text, identical to kafkade-core's
TRADEMARKS.md                                   # new; adapted from kafkade-core's, for toku
Cargo.toml                                      # [workspace.package] license = "AGPL-3.0-only"
deny.toml                                       # [licenses] allow-list and sqlcipher-src exception; header comment
.github/workflows/validate.yml                  # Security audit: check advisories licenses
README.md                                       # "Open source" line, ## License, acknowledgments
CONTRIBUTING.md                                 # ## License; outside code not accepted yet
AGENTS.md                                       # License line under Conventions
PRODUCT.md                                      # "MIT licensed"
brand/brand-guidelines.md                       # ## Licensing: AGPL and the names policy
ROADMAP.md                                      # decision rows 16 and 9, §11.1 and the tree comment
CHANGELOG.md                                    # Unreleased: Changed
crates/toku-meta/tests/fixtures/author_OL79034A.json   # drop "bio" (P2)
crates/toku-meta/tests/fixtures/README.md       # new; where the recorded responses came from
```

### Source code: User Story 2 (runner pull request)

```text
Cargo.toml                                      # kafkade-store from v0.1.0; rusqlite 0.44
Cargo.lock
deny.toml                                       # [sources]; drop the RUSTSEC-2026-0502 ignore
.cargo/audit.toml                               # drop the RUSTSEC-2026-0502 ignore and its note
.github/workflows/validate.yml                  # Security audit: check advisories licenses sources
crates/toku-db/Cargo.toml                       # refinery out, kafkade-store in; sqlcipher features kept
crates/toku-db/src/database.rs                  # LIBRARY_MIGRATIONS; one migrate() used by every open*; carry-over
crates/toku-db/src/error.rs                     # DbError::Migration wraps StoreError
crates/toku-db/src/library_check.rs             # progress(), refinery fallback; older-step test on migrate_to
crates/toku-db/src/reading.rs                   # older-step test on migrate_to
crates/toku-db/src/library_query.rs             # older-step test on migrate_to
crates/toku-db/src/lib.rs                       # export LIBRARY_MIGRATIONS
crates/toku-db/tests/migration_v26.rs           # LIBRARY_MIGRATIONS.migrate_to(25)
crates/toku-db/tests/migration_runner.rs        # new: carry-over and fingerprints for toku-library
crates/toku-sync/Cargo.toml                     # refinery out, kafkade-store in
crates/toku-sync/src/db.rs                      # SYNC_SERVER_MIGRATIONS; carry-over
crates/toku-sync/src/lib.rs                     # export SYNC_SERVER_MIGRATIONS
crates/toku-sync/tests/migrations.rs            # new: carry-over and fingerprints for toku-sync-server
AGENTS.md                                       # toku-db line, Database migrations rule, persisted-formats paragraph
ROADMAP.md                                      # current mentions of refinery
docs/validations/apple-xcframework-sqlcipher.md # dated update under "Dependency note"
CHANGELOG.md                                    # Unreleased: Changed, Security
```

**Structure Decision**: no new crate. The carry-over is a small private function in each of `toku-db` and `toku-sync`,
duplicated on purpose: it is temporary, and `toku-sync` doesn't depend on `toku-db`.

## Order of work

1. **Licence pull request** (User Story 1). The maintainer merges it before anything in step 3 merges.
2. **kafkade-core**: if P1 is A, the runner's contract says `adopt` works inside a transaction the caller holds, before
   v0.1.0 is built. Then kafkade-core releases v0.1.0 (its tasks T001 to T022).
3. **Runner pull request** (User Story 2), on top of the merged licence change.
4. **Afterwards**: the maintainer closes #291, and kafkade-core's version check reads toku on `v0.1.0` (SC-006).

## Planning decisions

Smaller choices made while planning, each with a recommendation. The maintainer accepted A for each on 2026-12-26.

### P1: Carrying over in one transaction

The runner contract gives `adopt` a `&mut Connection`. If it opens its own transaction with `BEGIN`, toku can't wrap
it together with dropping `refinery_schema_history`, which both specs require.

- **A (recommended)**: ask kafkade-core to say, in its runner contract, that `adopt` works inside a transaction the
  caller already holds, for example by using a savepoint. toku then begins an immediate transaction, checks again,
  calls `adopt`, drops the history table and commits. fond needs the same for its two sets.
- **B**: toku calls `adopt`, then drops the history in a second transaction, and every open drops a leftover history
  table on a library that is already marked. Works with any `adopt`, but needs a revision of spec FR-014 ("in one
  change") and keeps a cleanup step on every open until the carry-over code goes.
- **Status**: Decided by the maintainer on 2026-12-26: **A. kafkade-core's `adopt` works inside the caller's transaction**

### P2: The author biography in the Open Library fixture

- **A (recommended)**: remove the `bio` field. No code reads it, and the rest of the record is catalogue data
  ([research R3](research.md#r3-material-from-elsewhere)).
- **B**: keep it, with a CC BY-SA attribution in the fixtures README. Keeps the recording exact, but leaves text of
  unclear compatibility in an AGPL repository.
- **Status**: Decided by the maintainer on 2026-12-26: **A. Remove the `bio` field**

### P3: Where `toku-sync`'s migration tests run

- **A (recommended)**: locally, as part of the tasks' checks. CI keeps type-checking `toku-sync` only. The relay is
  dormant and its migrations aren't expected to change.
- **B**: add `cargo test -p toku-sync` to the non-gating CLI and dormant crates job. Keeps the relay's fingerprint
  test running, at the cost of building the relay's test dependencies on every run of that job. No change to
  `Validate` either way.
- **Status**: Decided by the maintainer on 2026-12-26: **A. Run `toku-sync`'s tests locally; CI keeps type-checking it**

## Complexity Tracking

No rule is broken, so nothing needs justifying.

## Architecture decisions

- None. The licence is decided in kafkade-core's
  [licensing decision](https://github.com/kafkade/kafkade-core/blob/main/docs/licensing.md) and the runner in its
  spec 003. [ADR-002](../../docs/adr/002-database-schema.md), which chose `refinery`, stays as history (spec FR-009,
  FR-020).

## Data, security, and recovery design *(mandatory)*

- **Migrations and compatibility**: tables and steps don't change. A new library is marked `toku-library` and runs
  steps 1 to 27. A library made by an earlier build is carried over once at the step `refinery` recorded
  ([data model](data-model.md#a-librarys-state-on-open)). A library from a newer build, one with a history past 27, an
  empty or missing history on a non-empty file, or another set's file is refused and left as it was. An older build
  opening a carried-over library fails at step 1 and leaves only an empty `refinery_schema_history` behind, which the
  new build ignores ([research R6](research.md#r6-carrying-over-and-the-runners-adopt)); this resolves the spec's
  unverified edge case. Backup format, sync protocol and encryption envelope versions don't change.
- **Failure and interruption handling**: each step and its progress commit together (the runner). The carry-over is
  one immediate transaction (P1, A), so a crash leaves either the unmarked library with its history, carried over
  again on the next open, or the carried-over library. A failed step leaves the previous step's state and a
  `DbError::Migration` naming the set and step.
- **Security boundaries**: the app unlocks an encrypted library before the carry-over or the runner sees it; neither
  handles keys. The newer `sqlcipher-src` (421.0.0) fixes RUSTSEC-2026-0502. The `[sources]` allow-list keeps any
  other GitHub source out of the shipped graph. Errors carry names and numbers, never contents.
- **Unchanged guarantees**: no library is created, reset, replaced or emptied because of this change. The FFI's C
  surface and the library check's JSON are unchanged. The licence pull request changes no code path except a test
  fixture.

## Verification *(mandatory)*

| Criterion | Command or procedure | Result | Evidence |
| --- | --- | --- | --- |
| FR-001 | `cargo metadata --no-deps --format-version 1 \| jq -r '.packages[] \| "\(.name) \(.license)"'` shows 12 × `AGPL-3.0-only`; `diff LICENSE ../kafkade-core/LICENSE` is empty | Pass | `cargo metadata` → 12 × `AGPL-3.0-only`; `cmp LICENSE ../kafkade-core/LICENSE` identical (2026-12-26) |
| FR-002 | Review: `TRADEMARKS.md` names toku, its mark, wordmark and app icon, and matches kafkade-core's policy | Pass | `TRADEMARKS.md` reviewed against kafkade-core's policy and fond's names-policy contract; names toku, mark, wordmark, lockups, icon, `com.kafkade.toku` |
| FR-003 | Review against [research R3](research.md#r3-material-from-elsewhere); `cargo test -p toku-meta` passes with `bio` removed (P2) | Pass | Research R3 items handled: fonts already carry OFL files (now also in README Acknowledgments), Open Library fixtures trimmed with a README, Goodreads sample unchanged; `cargo test -p toku-meta` 38 passed |
| FR-004 | `cargo deny --manifest-path crates/toku-ffi/Cargo.toml --locked check advisories licenses` passes | Pass | `cargo deny … check advisories licenses` → `advisories ok, licenses ok` with cargo-deny 0.22.2 and 0.19.9 |
| FR-005 | The pull request's Security audit runs `check advisories licenses`; removing the `sqlcipher-src` exception locally makes it fail naming the crate, then restore | Pass | `validate.yml` Security audit runs `check advisories licenses` (actionlint clean); without the exception: `licenses FAILED`, `sqlcipher-src` rejected for `blessing`/`WTFPL`; restored → ok. On #350, the Security audit ran `check advisories licenses` and passed (run 52017064680) |
| FR-006 | `grep -rn -w MIT README.md CONTRIBUTING.md AGENTS.md PRODUCT.md brand/brand-guidelines.md ROADMAP.md` finds only the roadmap's replaced decision | Pass | grep finds only the roadmap's replaced decision (history), README's note that earlier releases stay MIT |
| FR-007 | Review: `CONTRIBUTING.md` and `README.md` say outside code isn't accepted yet, linking kafkade-core's licensing decision | Pass | README `Open source` line and CONTRIBUTING opening and `## License` say outside code isn't accepted yet, linking kafkade-core's licensing decision |
| FR-008 | Review: `CHANGELOG.md` `Unreleased` notes the change, its date, and that earlier releases and crates stay MIT | Pass | CHANGELOG `Unreleased` `### Changed` entry; date to confirm at merge |
| FR-009 | `git diff --stat -- docs/adr docs/validations` is empty in the licence pull request; released changelog sections unchanged | Pass | `git diff --stat -- docs/adr docs/validations` empty; released changelog sections untouched |
| FR-010 | `Cargo.toml` names kafkade-core's `v0.1.0` tag; `cargo deny … check sources` passes and lists only kafkade-core from GitHub | Pass | `Cargo.toml` `kafkade-store` `tag = "v0.1.0"`, locked at `0ae85185`; cargo-deny 0.22.2 `sources ok` with `required-git-spec = "tag"` and only kafkade-core allowed from GitHub |
| FR-011 | `cargo tree -i rusqlite --workspace --all-features` shows 0.44 only; `cargo tree -i refinery --workspace --all-features` finds nothing; `cargo test -p toku-db --features sqlcipher-vendored-openssl` passes locally (the pull request's SQLCipher job is recorded under FR-021) | Pass | `cargo tree -i refinery` → no such package; `cargo tree -i rusqlite --workspace --all-features` → 0.44.0 only; `cargo test -p toku-db --features sqlcipher-vendored-openssl` 298 passed |
| FR-012 | `cargo deny --manifest-path crates/toku-ffi/Cargo.toml --locked check advisories` passes with no ignore for RUSTSEC-2026-0502; `grep -rn 0502 deny.toml .cargo/audit.toml` finds nothing | Pass | `check advisories` ok with no RUSTSEC-2026-0502 ignore; `grep 0502 deny.toml .cargo/audit.toml` empty; `sqlcipher-src` 421.0.0 in the app graph |
| FR-013 | Review: both sets list every SQL file in order with `refinery`'s numbers; `git diff --stat -- crates/toku-db/migrations crates/toku-sync/migrations` is empty | Pass | 27 and 10 steps generated from the file names; `git diff --stat -- crates/toku-db/migrations crates/toku-sync/migrations` empty |
| FR-014 | `cargo test -p toku-db --test migration_runner` and `cargo test -p toku-sync --test migrations` (carry-over at 27, at a lower step, refused past the last step, refused with an empty history, second open changes nothing) | Pass | `migration_runner` (9 tests, including four concurrent openers, + encrypted) and `toku-sync` `migrations` (5 tests) pass; `database.rs` unit tests for the race and the rollback pass |
| FR-015 | `cargo test -p toku-db library_check` (runner progress, `refinery` fallback, read-only); `LegacyLibraryMigrationTests` pass | Pass | library-check tests (13) and `inspect_reads_a_library_made_by_refinery` pass; `LegacyLibraryMigrationTests` 28 passed |
| FR-016 | Review and a test: a refused carry-over's message names the set and step and contains no row values | Pass | `a_history_past_the_last_step_is_refused_unchanged`: message names `toku-library` and 28, no row values (relay: `toku-sync-server`, 11) |
| FR-017 | `grep -rn refinery crates` finds only the carry-over code and its tests; the four older-step tests pass on `migrate_to` | Pass | No code uses `refinery` (two doc comments mention it as history); the four older-step tests pass on `migrate_to` |
| FR-018 | Same tests as FR-014, on plain SQLite and with `--features sqlcipher-vendored-openssl` | Pass | Same tests, plain and with `--features sqlcipher-vendored-openssl` (298 passed) |
| FR-019 | Fingerprint tests pass; a one-space edit to each set's V1 fails them naming step 1; edit undone | Pass | A one-space edit to each set's V1 fails with "released step 1 changed"; edits undone |
| FR-020 | `grep -rn -i refinery AGENTS.md ROADMAP.md docs/validations CHANGELOG.md` finds only history and the changelog entry | Pass | `grep -rn -i refinery AGENTS.md ROADMAP.md docs/validations CHANGELOG.md`: only "until 2026-12"/"was refinery" history notes, the dated validation update, and the changelog entry |
| FR-021 | The runner pull request's `Validate` gate passes, including the Apple jobs; the separate *SQLCipher feature (toku-db)* job, which isn't part of `Validate`, passes too, recorded on its own | Pass | #351 merged as `151b664`; run 52028889350: `Validate` passed (Windows, macOS, Apple iOS and macOS, Security audit), and the separate *SQLCipher feature (toku-db)* job passed |
| SC-001 | Same as FR-001 and FR-006 | Pass | As FR-001 and FR-006 |
| SC-002 | Same as FR-004; `deny.toml`'s only exception is `sqlcipher-src` | Pass | As FR-004; the only exception is `sqlcipher-src` |
| SC-003 | User Story 2 scenarios 1 to 8 via the FR-014, FR-015, FR-017, FR-019 and FR-020 rows, plain and encrypted | Pass | Scenarios 1–8 via the FR-014, FR-015, FR-017, FR-019, FR-020 rows, plain and encrypted |
| SC-004 | Same as FR-011 | Pass | As FR-011 |
| SC-005 | Same as FR-012; after merging, a manual run of `audit.yml` reports no RUSTSEC-2026-0502 (T042); #291 closed by the maintainer | Pass | #291 closed; on merged `main`, `cargo audit` (cargo-audit 0.23.0, as `audit.yml` installs it) exits 0 with no RUSTSEC-2026-0502; its 5 warnings are unmaintained/yanked notices. The `audit.yml` workflow itself hasn't run since the merge |
| SC-006 | kafkade-core's version check shows toku on `v0.1.0` and nothing unknown | Pass | `version-check start --app toku` (kafkade/github-infra#17, 2026-12-26 16:55 PST): "Clear: toku" at `151b664`, no "Couldn't tell" or "Possible matches" rows, so `kafkade-store` 0.1.0 matched the `v0.1.0` release commit; only unmaintained notices. The run's INCOMPLETE status comes from `--app toku` checking one app |

Baseline before any change (T001, 2026-12-26, unchanged `main`): `cargo deny --manifest-path crates/toku-ffi/Cargo.toml
--locked check advisories` → `advisories ok` (cargo-deny 0.19.9); `cargo test -p toku-db -p toku-meta` → 312 passed, 0
failed (`toku-meta` alone: 38 passed).

## Revisions

### 2026-12-26: after an independent review and a comparison with fond's plan (accepted by the maintainer on 2026-12-26)

A review by a second model (GPT, `gpt-6.2-sol`), and fond's plan for the same work
(`fond/specs/005-licence-migration-runner`), found the following. Each was checked against the code before it was
taken. research.md, data-model.md, the contract, quickstart.md and tasks.md already carry them; the sections above are
left as accepted.

1. **The carry-over checks the history belongs to this set** (was blocking). The library and the relay both kept
   `refinery_schema_history`, and both start with a step 1 called `initial_schema`, so a relay file opened as a library
   would have been adopted, lost its history, and failed at step 11. The carry-over now accepts only rows for steps 1 to
   k with no gaps whose names match the set's, checked again under the lock
   ([research R6](research.md#r6-carrying-over-and-the-runners-adopt),
   [data model](data-model.md#a-librarys-state-on-open)). This narrows spec FR-014's "anything else is refused".
2. **Encrypting or decrypting a library keeps its marks** (was blocking). SQLCipher's `sqlcipher_export` doesn't copy
   `user_version` or `application_id`, so the CLI's encrypt and decrypt would have produced libraries the next open
   refuses. `crypt_migrate` copies both, and the CLI checks the copy before swapping
   ([research R10](research.md#r10-encrypting-and-decrypting-a-library-found-in-review)). Adds
   `crates/toku-db/src/crypt_migrate.rs` and `crates/toku-cli/src/main.rs` to User Story 2.
3. **Nothing is written before a refusal.** Opening set `journal_mode=WAL` before migrating, which writes to a file the
   runner then refuses. The order becomes: key, foreign keys, `progress`, carry-over, WAL, `migrate` (superseded by
   the fourth round below: WAL comes only after `migrate` succeeds). The carry-over's
   transaction rolls back explicitly on any error, and a library another opener carried over first counts as success.
4. **More tests**: two openers at once; a legacy library made with a key; each set's history opened as the other set;
   gapped and empty histories; refusals leave the bytes unchanged with no `-wal`; encrypt and decrypt round trips; and
   an FFI-level test of the library check on a `refinery`-made library, because the app's
   `LegacyLibraryMigrationTests` build their fixture through the FFI, which marks it after this change.
5. **The library check reads in one read transaction**, so a carry-over by another connection can't fall between
   `progress` and the history read, and none of the new states becomes an FFI error
   ([contract](contracts/library-inspection.md)).
6. **Older builds and backups**: the changelog says a library opened by the new build can't be opened by an earlier one,
   while backups move both ways ([research R11](research.md#r11-backups-and-older-builds-found-in-review)), as
   `AGENTS.md` asks of persisted changes.
7. **Licence statements**: the relay image's `org.opencontainers.image.licenses` label in `crates/toku-sync/Dockerfile`
   becomes `AGPL-3.0-only`; the names policy names the bundle identifier `com.kafkade.toku`
   ([research R13](research.md#r13-other-licence-statements-found-in-review)). This extends spec FR-002 and FR-006
   within their intent.
8. **Dates**: kafkade-core's licensing decision is dated 2026-12-25, and toku's change takes effect when its pull
   request merges. The roadmap note cites the 2026-12-25 decision and the changelog uses the merge date, instead of
   spec FR-006's "replaced on 2026-12-26".
9. **The source pin**: `[sources]` adds `required-git-spec = "tag"`, as kafkade-core's conventions show.
10. **Facts corrected**: `sqlcipher-src` 421.0.0 bundles SQLCipher 4.21.0 on SQLite 3.54.1, not 3.55. The licence
    configuration was verified with cargo-deny 0.22.2, the version CI pins
    ([research R2](research.md#r2-the-licence-checks-configuration)).
11. **New planning decision P4** (below), from fond's research R8.

Second round, same reviewer model:

1. **Step 1 is the same name in both sets**, so the history check alone can't tell a relay file at step 1 from a
   library at step 1. A valid history also needs the set's own first tables (`books`; `libraries` and `ops`), and the
   library check uses the same test ([data model](data-model.md#a-librarys-state-on-open)).
2. **The CLI's check of an encrypted or decrypted copy compares the header fields and any legacy history step
   directly**, since the runner's `progress` refuses an unmarked legacy file and the CLI can convert one before it is
   ever opened.
3. **"Unchanged" is defined for refused files**: same schema, rows and header fields; identical bytes and no sidecar
   files for rollback-journal files. A file already in WAL mode can be checkpointed by SQLite when closed.
4. **Real legacy fixtures**: before removing `refinery`, the current build writes small library (steps 10 and 27) and
   relay (step 10) fixtures, committed with their provenance; the valid carry-over and FFI tests use them. The
   recheck under the lock and a rollback after `adopt` get deterministic unit tests.
5. **The CLI's `sqlcipher` build** is compiled in the checks, and the *SQLCipher* job's result is recorded on its own,
   since it isn't part of `Validate`. The relay sets `busy_timeout` before taking the lock.
6. **kafkade-core already does P1**: its uncommitted `runner.rs` runs `adopt` in a savepoint when the caller holds a
   transaction. T017 now asks only that the contract and a test say so.

Third round, same reviewer model:

1. **One predicate for legacy histories** ("a legacy history for this set": the set's first tables, steps 1 to k, names
   matching where the set has the step; in range or ahead), used by the carry-over and the library check alike.
2. **The fixtures can be committed**: `.gitignore` ignores `*.db`, so T019 adds exceptions for the two fixture folders.
   The generators live in the crates' own test modules and are deleted before `refinery` is removed.
3. **The rollback test fails after the history is dropped**, so it proves the drop rolls back too.
4. **The SQLCipher job is recorded separately** from `Validate`, which doesn't include it (FR-021 row, quickstart,
   T042).
5. **Reported to kafkade-core, not changed here**: in kafkade-core's uncommitted `runner.rs`, `apply_up_to` never
   commits a step it has applied, so it would retry the same step forever. T018 now requires kafkade-core's own tests
   to pass at the `v0.1.0` tag.

Fourth round, same reviewer model:

1. **WAL is set only after `migrate` succeeds**, so a refusal from `migrate` itself (another opener could claim an empty
   file for the other set between `progress` and `migrate`) also comes before any write. The suggested race test was
   not added: with this order the refusal paths can't reach the WAL switch.
2. **Tests fail for the right reason**: User Story 2 first compiles on the runner without the carry-over (T022 to
   T027), then the new tests are written and fail, then the carry-over, library check and copy fixes land.

Fifth round, same reviewer model:

1. **Task rows cleaned up**: seven rows carried a leftover second ID from renumbering.
2. **Expected failures listed in full**, and the legacy encrypt and decrypt tests split into preservation (passes on
   the baseline) and reopening (needs the carry-over).
3. **One shared predicate in code**: `legacy_history` in `crates/toku-db/src/legacy.rs` (T032), which the library check
   (T034) then reuses.
4. **Evidence recorded when it exists**: the pull request's jobs when it's opened, and the weekly audit after merging
   (T042), not in the local checks (T040). The FR-011 and SC-005 Verification rows say the same.

Rejected: none. One point was weighed down rather than dropped: the AGPL's §5(d) and §6 duties bind people who change
and pass on toku rather than kafkade's own builds, so P4 is about practice and the dependencies' notices, not a
blocker for these pull requests ([research R12](research.md#r12-legal-notices-inside-the-app-found-by-comparing-with-fond)).

#### P4: Legal and third-party notices in the app

- **A (recommended)**: not in these pull requests. With the maintainer's say-so, open an issue like kafkade/fond#270
  for toku: an About section on iPhone and Mac (extending N-10's screen) with the AGPL notice, a link to the source,
  the names policy, and the bundled notices of the Rust dependencies the app ships, done before a build goes to anyone
  but the owner, and raised with kafkade-core so every app shares the wording.
- **B**: add it to the licence pull request. Adds app code and UI tests to a change that otherwise touches no code
  path.
- **Status**: Decided by the maintainer on 2026-12-26: **A. Not in these pull requests; an issue like kafkade/fond#270, opened when the maintainer says so** (opened as #352)

### 2026-12-26: during implementation (no design change)

1. **Lock wait for the whole open.** A new test that opens one legacy library from four threads
   at once failed about one run in three on the SQLCipher build with "database is locked":
   library connections have no lock wait, and the reads before the runner's calls and the switch
   to WAL failed at once. `migrate` in `database.rs` now waits up to 5 seconds throughout (the
   runner's own default) and restores the connection's setting afterwards; six runs then passed.
2. **The carry-over's first check reads in one snapshot** (found by a code review): another
   opener's commit could otherwise land between its reads and fail the open with "no such
   table". Same fix in `toku-sync`. The four-thread test doesn't hit this window reliably, so it
   isn't proof of the fix; the fix mirrors `read_step`.
3. **Carry-over refusals are `DbError::LegacyHistory`**, not `DbError::Migration`, which holds the
   runner's own `StoreError` (data model, Errors).

### 2026-12-26: the carry-over removed

Ordered by the maintainer on 2026-12-26 ("remove the refinery carry-over in fond and toku"): no kafkade app has any
real-world data, so nothing made by an earlier build needs carrying over. This reverses kafkade-core D3 for toku, and
FR-014, FR-015's history reading and FR-018's carry-over tests no longer apply.

1. **Code removed**: `crates/toku-db/src/legacy.rs`, the library's carry-over in `database.rs`, the relay's in
   `crates/toku-sync/src/db.rs`, and `DbError::LegacyHistory`. Opening reads the runner's `progress` (refusing before
   anything is locked or written), then runs `migrate`, then turns on WAL. An unmarked, non-empty file, such as one an
   earlier build made with `refinery`, is refused by the runner as `StoreError::UnmarkedNotEmpty`, unchanged.
2. **The library check** reads only the runner's marks: a `refinery`-made library is reported as not a toku library,
   with no step ([contract](contracts/library-inspection.md)).
3. **Encrypting and decrypting** compare only the two header fields; `MigrationMarks` loses `legacy_step`.
4. **Tests and fixtures**: the carry-over, race, rollback, gapped-history, past-the-last-step, two-opener, encrypted
   carry-over, legacy encrypt and decrypt, and FFI history-reading tests are gone, with the `refinery`-made fixtures
   in `crates/toku-db/tests/fixtures/` and `crates/toku-sync/tests/fixtures/` and their `.gitignore` and
   `.gitattributes` exceptions. New tests build a `refinery`-style file in place and show it is refused unchanged
   (`a_library_made_by_refinery_is_refused_unchanged`, `a_database_made_by_refinery_is_refused_unchanged`) and not
   a toku library (`a_library_made_by_refinery_is_not_a_toku_library`). The fingerprint tests (D2), the other
   refusal tests and the older-step tests stay.

research.md (R6, R7, R10), data-model.md, quickstart.md and tasks.md describe the carry-over as built at the time and
are left as history, with a pointer here.

## Approval

| Date | Gate | Decision |
| --- | --- | --- |
| 2026-12-26 | Plan | Accepted by the maintainer, with P1 to P3 as recommended. Tasks and implementation aren't authorized by this |
| 2026-12-26 | Plan revision | Accepted by the maintainer: the review revisions (all five rounds and the Verification row fixes) and P4 as recommended (A). Implementation isn't authorized by this |
| 2026-12-26 | Implementation | Authorized by the maintainer. User Story 1 can proceed now; User Story 2 waits for kafkade-core v0.1.0 (T018) |
